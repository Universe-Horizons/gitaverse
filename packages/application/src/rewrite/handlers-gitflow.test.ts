/**
 * The gitflow handlers on the in-memory model: configuration with rollback, start, finish of
 * every kind (merges, tags, deletion), all-or-nothing rollback on conflicts and failures, and
 * undo/redo of init and finish.
 */
import { describe, expect, it } from 'vitest';

import { ok } from '@git-averse/kernel';

import { expectErr, expectOk } from './__fixtures__/checks.js';
import { FakeRepo, brand, fakeError, fakePorts } from './__fixtures__/fake-repo.js';
import { createRewriteHandlers } from './handlers/index.js';
import {
  gitflowBase,
  gitflowFinishTargets,
  gitflowFromEntries,
  gitflowKeys,
  gitflowValues,
} from './internal/gitflow.js';
import type { MergeOptions, RewritePorts } from './ports.js';
import type { GitflowConfig, RewriteCommandKind, RewriteHandler } from './types.js';

function handler<K extends RewriteCommandKind>(
  type: K,
  ports?: RewritePorts,
): Required<RewriteHandler<K>> {
  const h = createRewriteHandlers(ports === undefined ? {} : { ports }).find(
    (x) => (x.type as string) === type,
  );
  if (h === undefined) throw new Error(type);
  // The handler registered for `type` is a `RewriteHandler<K>`.
  return h as unknown as Required<RewriteHandler<K>>;
}

const snap = {} as never;

const cfg: GitflowConfig = {
  main: 'main',
  develop: 'develop',
  prefixes: {
    feature: 'feature/',
    bugfix: 'bugfix/',
    release: 'release/',
    hotfix: 'hotfix/',
    support: 'support/',
  },
  versionTagPrefix: 'v',
};

function local(r: FakeRepo, values: ReadonlyMap<string, string>): void {
  for (const [key, value] of values) {
    r.config.push({ key, value, scope: 'local', origin: 'file:.git/config' });
  }
}

/** main and develop at a; HEAD on main; gitflow configured. */
function flow(): FakeRepo {
  const r = new FakeRepo();
  r.commit('a');
  r.refs.set('refs/heads/develop', r.oid('a'));
  local(r, gitflowValues(cfg));
  return r;
}

/** A merge port that makes merge commits on the model (or stops / fails when told). */
function merging(
  r: FakeRepo,
  o: { stopOn?: string; failOn?: string; seen?: MergeOptions[] } = {},
): RewritePorts {
  let n = 0;
  return fakePorts({
    merge: {
      merge: (_repo, m) => {
        o.seen?.push(m);
        const target = r.head.ref ?? '';
        if (o.failOn === target)
          return Promise.resolve({ ok: false, error: fakeError('HookRejected') });
        if (o.stopOn === target) {
          r.op = { kind: 'merge', heads: [] };
          return Promise.resolve(
            ok({
              status: 'stopped',
              reason: 'conflicts',
              operation: r.op,
              conflicts: [
                { path: 'c.txt' as never, pathLossy: false, kind: 'bothModified', type: 'file' },
              ],
              head: null,
            }),
          );
        }
        n++;
        const oid = r.commit(`merge-${String(n)}`, [r.head.oid ?? '', r.resolve(m.source) ?? '']);
        r.moveHead(oid);
        return Promise.resolve(ok({ status: 'merged', head: brand.oid(oid) }));
      },
    },
    sequencer: {
      abort: () => {
        r.op = { kind: 'none' };
        return Promise.resolve(ok(undefined));
      },
    },
  });
}

describe('gitflow configuration (pure)', () => {
  it('reads AVH keys (case-insensitive, last wins), with default prefixes', () => {
    expect(gitflowFromEntries([])).toBeNull();
    expect(gitflowFromEntries([{ key: 'gitflow.branch.master', value: 'main' }])).toBeNull();
    expect(
      gitflowFromEntries([
        { key: 'gitflow.branch.master', value: '' },
        { key: 'gitflow.branch.develop', value: 'dev' },
      ]),
    ).toBeNull();
    const c = gitflowFromEntries([
      { key: 'gitflow.branch.main', value: 'trunk' },
      { key: 'GitFlow.Branch.Develop', value: 'dev' },
      { key: 'gitflow.prefix.feature', value: 'f/' },
      { key: 'gitflow.prefix.feature', value: 'feat/' },
    ]);
    expect(c).toEqual({
      main: 'trunk',
      develop: 'dev',
      prefixes: { ...cfg.prefixes, feature: 'feat/' },
      versionTagPrefix: '',
    });
    expect(
      gitflowFromEntries([...gitflowValues(cfg)].map(([key, value]) => ({ key, value }))),
    ).toEqual(cfg);
    expect(gitflowKeys()).toHaveLength(8);
    expect(gitflowBase(cfg, 'hotfix')).toBe('main');
    expect(gitflowBase(cfg, 'support')).toBe('main');
    expect(gitflowBase(cfg, 'feature')).toBe('develop');
    expect(gitflowFinishTargets(cfg, 'support')).toEqual([]);
    expect(gitflowFinishTargets(cfg, 'bugfix')).toEqual(['develop']);
  });
});

describe('gitflow.init', () => {
  it('writes the config, creates develop; undo restores the previous values; redo again', async () => {
    const r = new FakeRepo();
    r.commit('a');
    r.config.push({ key: 'gitflow.prefix.feature', value: 'old/', scope: 'local', origin: 'x' });
    r.config.push({ key: 'gitflow.prefix.hotfix', value: 'global/', scope: 'global', origin: 'y' });
    const h = handler('gitflow.init');
    expect(h.kind).toBe('local');
    expect(h.touches({ config: cfg })).toEqual(['config', 'refs']);
    expect(h.describe({ config: cfg }).fallback).toBe('Set up gitflow');
    expect(h.schema.safeParse({ config: { ...cfg, main: '-x' } }).success).toBe(false);
    expect(h.schema.safeParse({ config: { ...cfg, versionTagPrefix: 'a..' } }).success).toBe(false);
    expect(
      h.schema.safeParse({ config: { ...cfg, prefixes: { ...cfg.prefixes, feature: 'a b' } } })
        .success,
    ).toBe(false);
    expectOk(await h.preconditions(r.ctx(), { config: cfg }));
    expectErr(
      await h.preconditions(r.ctx(), { config: { ...cfg, develop: 'main' } }),
      'InvalidArgument',
    );
    expectErr(await h.preconditions(new FakeRepo().ctx(), { config: cfg }), 'PreconditionFailed');
    const out = expectOk(await h.execute(r.ctx(), { config: cfg }));
    expect(out.created).toEqual([{ ref: 'refs/heads/develop', before: null, after: r.oid('a') }]);
    expect(out.previous['gitflow.prefix.feature']).toBe('old/');
    expect(out.previous['gitflow.prefix.hotfix']).toBeNull();
    expect(gitflowFromEntries(r.config)).toEqual(cfg);
    expectOk(await h.undo(r.ctx(), { config: cfg }, snap, out));
    expect(r.refs.has('refs/heads/develop')).toBe(false);
    expect(r.config.filter((e) => e.scope === 'local')).toEqual([
      expect.objectContaining({ key: 'gitflow.prefix.feature', value: 'old/' }),
    ]);
    expectOk(await h.redo(r.ctx(), { config: cfg }, snap, out));
    expect(r.refs.get('refs/heads/develop')).toBe(r.oid('a'));
    expect(gitflowFromEntries(r.config)).toEqual(cfg);
  });

  it('creates a missing main at HEAD, and rolls back when writing the config fails', async () => {
    const r = new FakeRepo();
    r.commit('a');
    r.onBranch('other', 'a');
    r.refs.delete('refs/heads/main');
    const h = handler('gitflow.init');
    r.failNext('config.set', fakeError('Io'));
    expectErr(await h.execute(r.ctx(), { config: cfg }), 'Io');
    expect(r.refs.has('refs/heads/main')).toBe(false);
    expect(r.refs.has('refs/heads/develop')).toBe(false);
    const out = expectOk(await h.execute(r.ctx(), { config: cfg }));
    expect(out.created.map((c) => c.ref)).toEqual(['refs/heads/main', 'refs/heads/develop']);
    r.failNext('config.list', fakeError('Io'));
    expectErr(await h.execute(r.ctx(), { config: cfg }), 'Io');
  });

  it('undo refuses when a created branch moved', async () => {
    const r = new FakeRepo();
    r.commit('a');
    r.commit('b', ['a']);
    const h = handler('gitflow.init');
    const out = expectOk(await h.execute(r.ctx(), { config: cfg }));
    r.refs.set('refs/heads/develop', r.oid('b'));
    expectErr(await h.undo(r.ctx(), { config: cfg }, snap, out), 'UndoConflict');
    expectErr(await h.redo(r.ctx(), { config: cfg }, snap, out), 'UndoConflict');
  });
});

describe('gitflow.start', () => {
  it('creates the prefixed branch from its base and checks it out', async () => {
    const r = flow();
    r.commit('d', ['a']);
    r.refs.set('refs/heads/develop', r.oid('d'));
    const h = handler('gitflow.start');
    expect(h.refsTouched({ kind: 'feature', name: 'x' })).toBe('all');
    expect(h.describe({ kind: 'feature', name: 'x' }).fallback).toBe('Start feature x');
    expect(h.schema.safeParse({ kind: 'feature', name: 'x', base: '-b' }).success).toBe(false);
    expectOk(await h.preconditions(r.ctx(), { kind: 'feature', name: 'x' }));
    const out = expectOk(await h.execute(r.ctx(), { kind: 'feature', name: 'x' }));
    expect(out).toEqual({
      branch: 'refs/heads/feature/x',
      oid: r.oid('d'),
      pre: { ref: 'refs/heads/main', oid: r.oid('a') },
    });
    expect(r.head.ref).toBe('refs/heads/feature/x');
    const hot = expectOk(await h.execute(r.ctx(), { kind: 'hotfix', name: '1', base: r.oid('a') }));
    expect(hot.oid).toBe(r.oid('a'));
    expectErr(await h.preconditions(r.ctx(), { kind: 'feature', name: 'x' }), 'PreconditionFailed');
    expectErr(await h.preconditions(r.ctx(), { kind: 'feature', name: 'a..b' }), 'InvalidArgument');
    expectErr(await h.execute(r.ctx(), { kind: 'feature', name: 'a..b' }), 'InvalidArgument');
    expectErr(await h.execute(r.ctx(), { kind: 'feature', name: 'x' }), 'PreconditionFailed');
    expectErr(
      await h.preconditions(new FakeRepo({ bare: true }).ctx(), { kind: 'feature', name: 'x' }),
      'PreconditionFailed',
    );
    const plain = new FakeRepo();
    plain.commit('a');
    expectErr(
      await h.preconditions(plain.ctx(), { kind: 'feature', name: 'x' }),
      'PreconditionFailed',
    );
    expectErr(await h.execute(plain.ctx(), { kind: 'feature', name: 'x' }), 'PreconditionFailed');
  });
});

describe('gitflow configuration read back from git config', () => {
  it('refuses hand-edited invalid branch names (PreconditionFailed), never Internal', async () => {
    for (const develop of ['-x', 'a b', 'a..b']) {
      const r = new FakeRepo();
      r.commit('a');
      local(r, gitflowValues({ ...cfg, develop }));
      const start = handler('gitflow.start');
      expectErr(
        await start.preconditions(r.ctx(), { kind: 'feature', name: 'x' }),
        'PreconditionFailed',
      );
      expectErr(await start.execute(r.ctx(), { kind: 'feature', name: 'x' }), 'PreconditionFailed');
      expectErr(
        await handler('gitflow.finish', merging(r)).execute(r.ctx(), {
          kind: 'feature',
          name: 'x',
          keepBranch: false,
          rebase: true,
        }),
        'PreconditionFailed',
      );
      expect(r.calls).toEqual([]);
    }
  });

  it('rejects a base that is not a revision in the schema', () => {
    const h = handler('gitflow.start');
    expect(h.schema.safeParse({ kind: 'feature', name: 'x', base: 'x\u0001' }).success).toBe(false);
    expect(h.schema.safeParse({ kind: 'feature', name: 'x', base: 'HEAD~1' }).success).toBe(true);
  });
});

describe('gitflow.finish', () => {
  function featureRepo(): FakeRepo {
    const r = flow();
    r.commit('f1', ['a']);
    r.onBranch('feature/x', 'f1');
    return r;
  }

  const p = (kind: 'feature' | 'release' | 'hotfix' | 'bugfix', name: string) => ({
    kind,
    name,
    keepBranch: false,
    rebase: false,
  });

  it('merges a feature into develop with --no-ff and deletes it; undo/redo restore', async () => {
    const r = featureRepo();
    const seen: MergeOptions[] = [];
    const h = handler('gitflow.finish', merging(r, { seen }));
    expect(h.describe(p('feature', 'x')).fallback).toBe('Finish feature x');
    expect(h.schema.safeParse({ kind: 'support', name: 'x' }).success).toBe(false);
    expectOk(await h.preconditions(r.ctx(), p('feature', 'x')));
    const out = expectOk(await h.execute(r.ctx(), p('feature', 'x')));
    expect(seen).toEqual([
      {
        source: 'refs/heads/feature/x',
        ff: 'no',
        message: "Merge branch 'feature/x' into develop",
      },
    ]);
    expect(out.mergedInto).toEqual(['refs/heads/develop']);
    expect(out.tag).toBeUndefined();
    expect(out.pre).toEqual({ ref: 'refs/heads/feature/x', oid: r.oid('f1') });
    expect(out.post.ref).toBe('refs/heads/develop');
    expect(r.refs.has('refs/heads/feature/x')).toBe(false);
    const after = new Map(r.refs);
    expectOk(await h.undo(r.ctx(), p('feature', 'x'), snap, out));
    expect(r.refs.get('refs/heads/feature/x')).toBe(r.oid('f1'));
    expect(r.refs.get('refs/heads/develop')).toBe(r.oid('a'));
    expect(r.head).toMatchObject({ kind: 'branch', ref: 'refs/heads/feature/x', oid: r.oid('f1') });
    expectOk(await h.redo(r.ctx(), p('feature', 'x'), snap, out));
    expect(r.refs).toEqual(after);
    expect(r.head.ref).toBe('refs/heads/develop');
    expectErr(await h.redo(r.ctx(), p('feature', 'x'), snap, out), 'UndoConflict');
  });

  it('release: merges into main, tags it, merges the tag into develop', async () => {
    const r = flow();
    r.commit('r1', ['a']);
    r.onBranch('release/1.0', 'r1');
    const seen: MergeOptions[] = [];
    const h = handler('gitflow.finish', merging(r, { seen }));
    const out = expectOk(
      await h.execute(r.ctx(), { ...p('release', '1.0'), tagMessage: 'Release\n' }),
    );
    expect(out.mergedInto).toEqual(['refs/heads/main', 'refs/heads/develop']);
    expect(out.tag).toBe('refs/tags/v1.0');
    expect(seen.map((m) => [m.source, m.message])).toEqual([
      ['refs/heads/release/1.0', "Merge branch 'release/1.0' into main"],
      ['refs/tags/v1.0', "Merge tag 'v1.0' into develop"],
    ]);
    expect(r.refs.get('refs/tags/v1.0')).toBe(r.refs.get('refs/heads/main'));
    expectOk(await h.undo(r.ctx(), p('release', '1.0'), snap, out));
    expect(r.refs.has('refs/tags/v1.0')).toBe(false);
    expect(r.refs.get('refs/heads/main')).toBe(r.oid('a'));
    expect(r.head.ref).toBe('refs/heads/release/1.0');
  });

  it('keeps the branch and rebases a feature onto develop first', async () => {
    const r = featureRepo();
    const starts: unknown[] = [];
    const ports = {
      ...merging(r),
      rebase: {
        start: (_repo: unknown, o: unknown) => {
          starts.push(o);
          return Promise.resolve(ok({ status: 'completed' as const, head: null }));
        },
      },
    };
    const h = handler('gitflow.finish', ports);
    const out = expectOk(
      await h.execute(r.ctx(), { ...p('feature', 'x'), keepBranch: true, rebase: true }),
    );
    expect(starts).toEqual([
      { upstream: 'develop', range: { from: 'develop', to: 'refs/heads/feature/x' } },
    ]);
    expect(r.refs.has('refs/heads/feature/x')).toBe(true);
    expect(out.refs.map((c) => c.ref)).toEqual(['refs/heads/develop']);
  });

  it('rolls back on a conflicting merge (Conflict with the step), state unchanged', async () => {
    const r = flow();
    r.commit('h1', ['a']);
    r.onBranch('hotfix/1', 'h1');
    const before = { refs: new Map(r.refs), head: { ...r.head } };
    const h = handler('gitflow.finish', merging(r, { stopOn: 'refs/heads/develop' }));
    const e = expectErr(await h.execute(r.ctx(), p('hotfix', '1')), 'Conflict');
    expect(e.details['step']).toBe('merge:develop');
    expect(e.details['paths']).toBe('c.txt');
    expect(r.op.kind).toBe('none');
    expect(r.refs).toEqual(before.refs);
    expect(r.head).toMatchObject({ kind: 'branch', ref: before.head.ref, oid: before.head.oid });
  });

  it('rolls back on a failing step and on a conflicting rebase', async () => {
    const r = featureRepo();
    const before = new Map(r.refs);
    const h = handler('gitflow.finish', merging(r, { failOn: 'refs/heads/develop' }));
    expectErr(await h.execute(r.ctx(), p('feature', 'x')), 'HookRejected');
    expect(r.refs).toEqual(before);
    const stopping = {
      ...merging(r),
      rebase: {
        start: () => {
          r.op = { kind: 'rebase' as const, interactive: false };
          return Promise.resolve(
            ok({
              status: 'stopped' as const,
              reason: 'conflicts' as const,
              operation: r.op,
              conflicts: [],
              head: null,
            }),
          );
        },
      },
    };
    const e = expectErr(
      await handler('gitflow.finish', stopping).execute(r.ctx(), {
        ...p('feature', 'x'),
        rebase: true,
      }),
      'Conflict',
    );
    expect(e.details['step']).toBe('rebase');
    expect(r.op.kind).toBe('none');
    r.failNext('branch.delete', fakeError('Io'));
    expectErr(
      await handler('gitflow.finish', merging(r)).execute(r.ctx(), p('feature', 'x')),
      'Io',
    );
    expect(r.refs).toEqual(before);
    expect(r.head.ref).toBe('refs/heads/feature/x');
  });

  it('rolls back a failing tag; logs a failing rollback', async () => {
    const r = flow();
    r.commit('r1', ['a']);
    r.onBranch('release/2', 'r1');
    const before = new Map(r.refs);
    r.failNext('tag.create', fakeError('Io'));
    expectErr(
      await handler('gitflow.finish', merging(r)).execute(r.ctx(), p('release', '2')),
      'Io',
    );
    expect(r.refs).toEqual(before);
    r.failNext('branch.delete', fakeError('Io'));
    r.failNext('refs.list', fakeError('Io'));
    // The first refs read (before) fails: nothing ran.
    expectErr(
      await handler('gitflow.finish', merging(r)).execute(r.ctx(), p('release', '2')),
      'Io',
    );
  });

  it('logs a rollback that cannot complete (abort, refs or restore failing)', async () => {
    const r = featureRepo();
    const ports = {
      ...merging(r, { stopOn: 'refs/heads/develop' }),
      sequencer: {
        ...merging(r).sequencer,
        abort: () => Promise.resolve({ ok: false as const, error: fakeError('GitFailed') }),
      },
    };
    expectErr(
      await handler('gitflow.finish', ports).execute(r.ctx(), p('feature', 'x')),
      'Conflict',
    );
    expect(r.logger.records.map((x) => x.msg)).toContain('gitflow rollback: abort failed');
    const r2 = featureRepo();
    const failing = merging(r2, { failOn: 'refs/heads/develop' });
    const h = handler('gitflow.finish', failing);
    const ctx = r2.ctx();
    const engine = ctx.engine as unknown as {
      refs: { list: (...a: unknown[]) => Promise<unknown> };
      branch: { checkout: (...a: unknown[]) => Promise<unknown> };
    };
    const list = engine.refs.list;
    let n = 0;
    engine.refs.list = (...a: unknown[]) => {
      n++;
      // The rollback's refs read fails (after the preconditions' and execute's reads).
      return n === 2 ? Promise.resolve({ ok: false, error: fakeError('Io') }) : list(...a);
    };
    expectErr(await h.execute(ctx, p('feature', 'x')), 'HookRejected');
    expect(r2.logger.records.map((x) => x.msg)).toContain('gitflow rollback: refs unreadable');
    const r3 = featureRepo();
    const ctx3 = r3.ctx();
    const e3 = ctx3.engine as unknown as {
      branch: { checkout: (...a: unknown[]) => Promise<unknown> };
    };
    const co = e3.branch.checkout;
    let m = 0;
    e3.branch.checkout = (...a: unknown[]) => {
      m++;
      return m === 2 ? Promise.resolve({ ok: false, error: fakeError('Io') }) : co(...a);
    };
    expectErr(
      await handler('gitflow.finish', merging(r3, { failOn: 'refs/heads/develop' })).execute(
        ctx3,
        p('feature', 'x'),
      ),
      'HookRejected',
    );
    expect(r3.logger.records.map((x) => x.msg)).toContain('gitflow rollback failed');
  });

  it('checks branches, tag, clean tree and configuration first', async () => {
    const r = featureRepo();
    const h = handler('gitflow.finish', merging(r));
    expectErr(await h.preconditions(r.ctx(), p('feature', 'nope')), 'NotFound');
    expectErr(await h.preconditions(r.ctx(), p('feature', 'a..b')), 'InvalidArgument');
    r.refs.set('refs/heads/release/3', r.oid('a'));
    r.refs.set('refs/tags/v3', r.oid('a'));
    expectErr(await h.preconditions(r.ctx(), p('release', '3')), 'PreconditionFailed');
    r.status = [{ path: 'x', index: '.', worktree: 'M', modes: {}, pathLossy: false }] as never;
    expectErr(await h.preconditions(r.ctx(), p('feature', 'x')), 'UnstagedChanges');
    expectErr(
      await h.preconditions(new FakeRepo({ bare: true }).ctx(), p('feature', 'x')),
      'PreconditionFailed',
    );
    const plain = new FakeRepo();
    plain.commit('a');
    expectErr(await h.preconditions(plain.ctx(), p('feature', 'x')), 'PreconditionFailed');
    expectErr(await h.execute(plain.ctx(), p('feature', 'x')), 'PreconditionFailed');
    expectErr(await handler('gitflow.finish').execute(r.ctx(), p('feature', 'x')), 'Unsupported');
  });

  it('undo refuses when a ref moved since the finish', async () => {
    const r = featureRepo();
    const h = handler('gitflow.finish', merging(r));
    const out = expectOk(await h.execute(r.ctx(), p('feature', 'x')));
    // An unrelated ref may move; HEAD may not.
    r.refs.set('refs/heads/main', r.oid('f1'));
    const merged = r.head.oid ?? '';
    r.moveHead(r.oid('a'));
    expectErr(await h.undo(r.ctx(), p('feature', 'x'), snap, out), 'UndoConflict');
    r.moveHead(merged);
    r.refs.set('refs/heads/feature/x', r.oid('a'));
    expectErr(await h.undo(r.ctx(), p('feature', 'x'), snap, out), 'UndoConflict');
    r.refs.delete('refs/heads/feature/x');
    r.onBranch('main');
    expectErr(await h.undo(r.ctx(), p('feature', 'x'), snap, out), 'UndoConflict');
  });
});
