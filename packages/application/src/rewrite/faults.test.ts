/**
 * Fault injection: every port call a rewrite handler makes fails once (`Io`), in turn. The
 * handler must answer a value (never throw), pass the failure on (or tolerate it where
 * documented), and the all-or-nothing commands must leave refs and HEAD as they were.
 */
import { describe, expect, it } from 'vitest';

import { ok } from '@git-averse/kernel';
import { InMemoryFileSystem } from '@git-averse/testing';

import { FakeRepo, brand, fakeError, fakePorts } from './__fixtures__/fake-repo.js';
import { createRewriteHandlers } from './handlers/index.js';
import type { RewritePorts } from './ports.js';
import type { RewriteCommandKind, RewriteHandler } from './types.js';

const methods = [
  'discovery.head',
  'discovery.operationState',
  'refs.list',
  'write-tree',
  'log.commit',
  'log.revParse',
  'log.isAncestor',
  'log.search',
  'log.containingRefs',
  'status.status',
  'config.list',
  'config.set',
  'config.unset',
  'reset',
  'checkout',
  'update-ref',
  'delete-ref',
  'read-tree',
  'discard',
  'clean',
  'branch.create',
  'branch.delete',
  'tag.create',
] as const;

function handler<K extends RewriteCommandKind>(
  type: K,
  ports: RewritePorts,
  fs?: InMemoryFileSystem,
): Required<RewriteHandler<K>> {
  const h = createRewriteHandlers({ ports, ...(fs === undefined ? {} : { fs }) }).find(
    (x) => (x.type as string) === type,
  );
  if (h === undefined) throw new Error(type);
  // The handler registered for `type` is a `RewriteHandler<K>`.
  return h as unknown as Required<RewriteHandler<K>>;
}

/** main: a ← b (HEAD), feature: a ← f, merge commit mc; develop at a; gitflow configured. */
function world(): FakeRepo {
  const r = new FakeRepo();
  r.commit('a');
  r.commit('b', ['a']);
  r.commit('f', ['a']);
  r.commit('mc', ['b', 'f']);
  r.moveHead(r.oid('b'));
  r.refs.set('refs/heads/feature', r.oid('f'));
  r.refs.set('refs/heads/develop', r.oid('a'));
  r.refs.set('refs/heads/stacked', r.oid('f'));
  r.config.push(
    { key: 'gitflow.branch.master', value: 'main', scope: 'local', origin: 'x' },
    { key: 'gitflow.branch.develop', value: 'develop', scope: 'local', origin: 'x' },
  );
  r.status = [{ path: 's.txt', index: 'A', worktree: '.', modes: {}, pathLossy: false }] as never;
  return r;
}

function ports(r: FakeRepo): RewritePorts {
  return fakePorts({
    merge: {
      merge: (_repo, o) => {
        if (o.squash === true) {
          r.index = 'f'.repeat(40);
          return Promise.resolve(ok({ status: 'squashed' as const, head: brand.oid(r.oid('b')) }));
        }
        const oid = r.commit(`m-${String(r.calls.length)}`, [
          r.head.oid ?? '',
          r.resolve(o.source) ?? '',
        ]);
        r.moveHead(oid);
        return Promise.resolve(ok({ status: 'merged' as const, head: brand.oid(oid) }));
      },
    },
    rebase: {
      start: () => {
        r.refs.set('refs/heads/stacked', r.oid('b'));
        r.moveHead(r.oid('mc'));
        return Promise.resolve(ok({ status: 'completed' as const, head: brand.oid(r.oid('mc')) }));
      },
    },
    cherryPick: {
      pick: () => {
        r.index = '9'.repeat(40);
        return Promise.resolve(ok({ status: 'completed' as const, head: brand.oid(r.oid('b')) }));
      },
    },
    sequencer: { abort: () => Promise.resolve(ok(undefined)) },
    conflicts: {
      list: () =>
        Promise.resolve(
          ok([
            {
              path: 'c.txt' as never,
              pathLossy: false,
              kind: 'bothModified' as const,
              type: 'file' as const,
            },
          ]),
        ),
      markResolved: () => Promise.resolve(ok(undefined)),
      takeSide: () => Promise.resolve(ok(undefined)),
    },
  });
}

interface Scenario {
  readonly name: string;
  readonly allOrNothing?: boolean;
  run(
    r: FakeRepo,
    p: RewritePorts,
    fs: InMemoryFileSystem,
  ): Promise<{ ok: boolean; error?: { code: string } }>;
}

const scenarios: Scenario[] = [
  {
    name: 'merge',
    run: (r, p) =>
      handler('merge', p).execute(r.ctx(), {
        source: 'feature',
        ff: 'no',
        allowUnrelatedHistories: false,
        noVerify: false,
      }),
  },
  {
    name: 'merge undo',
    async run(r, p) {
      const h = handler('merge', p);
      const params = {
        source: 'feature',
        ff: 'no' as const,
        allowUnrelatedHistories: false,
        noVerify: false,
      };
      const out = await h.execute(r.ctx(), params);
      if (!out.ok) return out;
      return h.undo(r.ctx(), params, {} as never, { ...out.value, indexBefore: 'e'.repeat(40) });
    },
  },
  {
    name: 'squash merge and undo',
    async run(r, p) {
      const h = handler('merge.squash', p);
      const params = { source: 'feature', allowUnrelatedHistories: false };
      const out = await h.execute(r.ctx(), params);
      if (!out.ok) return out;
      return h.undo(r.ctx(), params, {} as never, out.value);
    },
  },
  {
    name: 'fast-forward another branch',
    run: (r, p) =>
      handler('merge.fastForward', p).execute(r.ctx(), { branch: 'develop', target: 'main' }),
  },
  {
    name: 'rebase with to and update-refs, then undo and redo',
    async run(r, p) {
      const h = handler('rebase', p);
      const params = {
        upstream: 'main',
        to: 'main',
        root: false,
        rebaseMerges: false as const,
        updateRefs: true,
      };
      const pre = await h.preconditions(r.ctx(), params);
      if (!pre.ok) return pre;
      const out = await h.execute(r.ctx(), params);
      if (!out.ok) return out;
      const u = await h.undo(r.ctx(), params, {} as never, out.value);
      if (!u.ok) return u;
      return h.redo(r.ctx(), params, {} as never, out.value);
    },
  },
  {
    name: 'cherry-pick without commit, then redo',
    async run(r, p) {
      const h = handler('cherryPick', p);
      const params = {
        oids: [r.oid('f')],
        noCommit: true,
        recordOrigin: false,
        allowEmpty: false,
        keepRedundant: false,
      };
      const out = await h.execute(r.ctx(), params);
      if (!out.ok) return out;
      return h.redo(r.ctx(), params, {} as never, out.value);
    },
  },
  {
    name: 'gitflow init',
    allOrNothing: true,
    run: (r) =>
      handler('gitflow.init', fakePorts()).execute(r.ctx(), {
        config: {
          main: 'main',
          develop: 'dev2',
          prefixes: { feature: 'f/', bugfix: 'b/', release: 'r/', hotfix: 'h/', support: 's/' },
          versionTagPrefix: 'v',
        },
      }),
  },
  {
    name: 'gitflow finish release',
    allOrNothing: true,
    async run(r, p) {
      r.refs.set('refs/heads/release/1', r.oid('f'));
      r.onBranch('release/1');
      r.status = [];
      return handler('gitflow.finish', p).execute(r.ctx(), {
        kind: 'release',
        name: '1',
        keepBranch: false,
        rebase: false,
      });
    },
  },
  {
    name: 'conflict resolve',
    run: (r, p, fs) =>
      handler('conflict.resolve', p, fs).execute(r.ctx(), {
        path: 'c.txt',
        content: { kind: 'text', text: 'x' },
      }),
  },
];

describe('fault injection at every port call', () => {
  for (const s of scenarios) {
    it(`${s.name}: answers a value, passes the failure on, keeps all-or-nothing`, async () => {
      for (const method of methods) {
        const r = world();
        const p = ports(r);
        const fs = new InMemoryFileSystem();
        fs.seed({ '/repo/c.txt': 'conflict' });
        if (s.name.startsWith('gitflow finish')) {
          r.refs.set('refs/heads/release/1', r.oid('f'));
          r.onBranch('release/1');
        }
        const refsBefore = new Map(r.refs);
        const headBefore = { ...r.head };
        r.failNext(method, fakeError('Io'));
        const result = await s.run(r, p, fs);
        if (!result.ok) {
          expect(['Io', 'UndoConflict'], `${s.name} / ${method}`).toContain(result.error?.code);
          if (s.allOrNothing === true) {
            expect(r.refs, `${s.name} / ${method}: refs`).toEqual(refsBefore);
            expect(r.head.ref, `${s.name} / ${method}: HEAD`).toBe(headBefore.ref);
          }
        }
      }
    });
  }
});
