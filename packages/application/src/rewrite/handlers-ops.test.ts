/**
 * The sequencer handlers (continue / skip / abort) and the conflict handlers (take a side,
 * resolve with content or deletion, mark resolved with the leftover-marker warning) on the
 * in-memory model and an in-memory file system.
 */
import { describe, expect, it } from 'vitest';

import { ok } from '@git-averse/kernel';
import { InMemoryFileSystem } from '@git-averse/testing';

import { expectErr, expectOk } from './__fixtures__/checks.js';
import { FakeRepo, brand, fakeError, fakePorts } from './__fixtures__/fake-repo.js';
import { createRewriteHandlers } from './handlers/index.js';
import type { ConflictEntry, RewritePorts } from './ports.js';
import type { RewriteCommandKind, RewriteHandler } from './types.js';

function handler<K extends RewriteCommandKind>(
  type: K,
  ports?: RewritePorts,
  fs?: InMemoryFileSystem,
): Required<RewriteHandler<K>> {
  const h = createRewriteHandlers({
    ...(ports === undefined ? {} : { ports }),
    ...(fs === undefined ? {} : { fs }),
  }).find((x) => (x.type as string) === type);
  if (h === undefined) throw new Error(type);
  // The handler registered for `type` is a `RewriteHandler<K>`.
  return h as unknown as Required<RewriteHandler<K>>;
}

function repo(): FakeRepo {
  const r = new FakeRepo();
  r.commit('a');
  return r;
}

const entry = (path: string, type: ConflictEntry['type'] = 'file'): ConflictEntry => ({
  path: path as ConflictEntry['path'],
  pathLossy: false,
  kind: 'bothModified',
  type,
});

describe('sequencer handlers', () => {
  it('run during any operation and are not journaled', () => {
    for (const t of ['rewrite.continue', 'rewrite.skip', 'rewrite.abort'] as const) {
      const h = handler(t);
      expect(h.undoable).toBe(false);
      expect(h.allowDuringOperation).toEqual(['merge', 'rebase', 'cherryPick', 'revert']);
      expect(h.refsTouched({})).toEqual([]);
      expect(h.touches({})).toContain('index');
      expect(h.discardsWorktree({})).toBe(false);
      expect(h.schema.safeParse({ expect: 'nonsense' }).success).toBe(false);
    }
    expect(handler('rewrite.continue').describe({ expect: 'rebase' }).fallback).toBe(
      'Continue rebase',
    );
    expect(handler('rewrite.skip').describe({}).fallback).toBe('Skip the operation');
    expect(handler('rewrite.abort').describe({ expect: 'merge' }).fallback).toBe('Abort merge');
  });

  it('refuse when nothing is in progress, another operation is, or a bisect', async () => {
    const r = repo();
    const h = handler('rewrite.continue');
    expectErr(await h.preconditions(r.ctx(), {}), 'PreconditionFailed');
    r.op = { kind: 'merge', heads: [] };
    expectErr(await h.preconditions(r.ctx(), { expect: 'rebase' }), 'Stale');
    expectOk(await h.preconditions(r.ctx(), { expect: 'merge' }));
    r.op = { kind: 'bisect' };
    expectErr(await h.preconditions(r.ctx(), {}), 'PreconditionFailed');
    expectErr(await h.preconditions(new FakeRepo({ bare: true }).ctx(), {}), 'PreconditionFailed');
    r.failNext('discovery.operationState', fakeError('Io'));
    expectErr(await h.preconditions(r.ctx(), {}), 'Io');
  });

  it('continue and skip map the outcome', async () => {
    const r = repo();
    r.op = { kind: 'rebase', interactive: false };
    const ports = fakePorts({
      sequencer: {
        continue: () => Promise.resolve(ok({ status: 'completed', head: brand.oid(r.oid('a')) })),
        skip: () =>
          Promise.resolve(
            ok({
              status: 'stopped',
              reason: 'conflicts',
              operation: r.op,
              conflicts: [entry('x')],
              head: null,
            }),
          ),
      },
    });
    expect(expectOk(await handler('rewrite.continue', ports).execute(r.ctx(), {}))).toEqual({
      status: 'completed',
      conflicts: [],
      head: r.oid('a'),
    });
    expect(expectOk(await handler('rewrite.skip', ports).execute(r.ctx(), {}))).toEqual({
      status: 'stopped',
      reason: 'conflicts',
      operation: 'rebase',
      conflicts: [{ path: 'x', kind: 'bothModified', type: 'file' }],
      head: null,
    });
    expectErr(await handler('rewrite.continue').execute(r.ctx(), {}), 'Unsupported');
    const failing = fakePorts({
      sequencer: { continue: () => Promise.resolve({ ok: false, error: fakeError('Conflict') }) },
    });
    expectErr(await handler('rewrite.continue', failing).execute(r.ctx(), {}), 'Conflict');
  });

  it('abort reports what it aborted and where HEAD is', async () => {
    const r = repo();
    const ports = fakePorts({
      sequencer: {
        abort: () => {
          r.op = { kind: 'none' };
          return Promise.resolve(ok(undefined));
        },
      },
    });
    const h = handler('rewrite.abort', ports);
    expectErr(await h.execute(r.ctx(), {}), 'PreconditionFailed');
    r.op = { kind: 'cherryPick', head: brand.oid(r.oid('a')) };
    expect(expectOk(await h.execute(r.ctx(), { expect: 'cherryPick' }))).toEqual({
      aborted: 'cherryPick',
      head: r.oid('a'),
    });
    r.op = { kind: 'merge', heads: [] };
    expectErr(await h.execute(r.ctx(), { expect: 'rebase' }), 'Stale');
    expectErr(await handler('rewrite.abort').execute(r.ctx(), {}), 'Unsupported');
    const failing = fakePorts({
      sequencer: { abort: () => Promise.resolve({ ok: false, error: fakeError('GitFailed') }) },
    });
    expectErr(await handler('rewrite.abort', failing).execute(r.ctx(), {}), 'GitFailed');
    r.failNext('discovery.head', fakeError('Io'));
    expectErr(await h.execute(r.ctx(), {}), 'Io');
  });
});

/** Conflict ports over a mutable list of conflicted entries, recording calls. */
function conflictPorts(list: ConflictEntry[], calls: string[]): RewritePorts {
  return fakePorts({
    conflicts: {
      list: () => Promise.resolve(ok([...list])),
      takeSide: (_r, paths, side) => {
        calls.push(`take ${side} ${paths.join(',')}`);
        for (const p of paths)
          list.splice(
            list.findIndex((e) => e.path === p),
            1,
          );
        return Promise.resolve(ok(undefined));
      },
      markResolved: (_r, paths) => {
        calls.push(`mark ${paths.join(',')}`);
        for (const p of paths) {
          const i = list.findIndex((e) => e.path === p);
          if (i >= 0) list.splice(i, 1);
        }
        return Promise.resolve(ok(undefined));
      },
    },
  });
}

describe('conflict.takeSide', () => {
  it('takes a side for conflicted paths and reports what is left', async () => {
    const r = repo();
    const calls: string[] = [];
    const list = [entry('a.txt'), entry('b.txt'), entry('c.txt')];
    const h = handler('conflict.takeSide', conflictPorts(list, calls));
    expect(h.allowDuringOperation).toBe(true);
    expect(h.undoable).toBe(false);
    expect(h.describe({ paths: ['a'], side: 'ours' }).fallback).toBe('Take current for 1 file(s)');
    expect(h.describe({ paths: ['a'], side: 'theirs' }).fallback).toBe(
      'Take incoming for 1 file(s)',
    );
    expect(h.schema.safeParse({ paths: ['../x'], side: 'ours' }).success).toBe(false);
    expect(h.schema.safeParse({ paths: [], side: 'ours' }).success).toBe(false);
    expect(h.touches({ paths: ['a'], side: 'ours' })).toEqual(['index', 'worktree']);
    expect(h.refsTouched({ paths: ['a'], side: 'ours' })).toEqual([]);
    expect(h.discardsWorktree({ paths: ['a'], side: 'ours' })).toBe(false);
    expectOk(await h.preconditions(r.ctx(), { paths: ['a.txt'], side: 'ours' }));
    expectErr(
      await h.preconditions(new FakeRepo({ bare: true }).ctx(), { paths: ['a.txt'], side: 'ours' }),
      'PreconditionFailed',
    );
    const out = expectOk(await h.execute(r.ctx(), { paths: ['a.txt', 'b.txt'], side: 'theirs' }));
    expect(out).toEqual({ paths: ['a.txt', 'b.txt'], remaining: 1 });
    expect(calls).toEqual(['take theirs a.txt,b.txt']);
    expectErr(await h.execute(r.ctx(), { paths: ['zzz'], side: 'ours' }), 'NotFound');
    expectErr(
      await handler('conflict.takeSide').execute(r.ctx(), { paths: ['c.txt'], side: 'ours' }),
      'Unsupported',
    );
  });

  it('passes port failures through', async () => {
    const r = repo();
    const failing = fakePorts({
      conflicts: {
        list: () => Promise.resolve({ ok: false, error: fakeError('Io') }),
      },
    });
    expectErr(
      await handler('conflict.takeSide', failing).execute(r.ctx(), { paths: ['a'], side: 'ours' }),
      'Io',
    );
    const list = [entry('a')];
    const takeFails = fakePorts({
      conflicts: {
        list: () => Promise.resolve(ok(list)),
        takeSide: () => Promise.resolve({ ok: false, error: fakeError('GitFailed') }),
      },
    });
    expectErr(
      await handler('conflict.takeSide', takeFails).execute(r.ctx(), {
        paths: ['a'],
        side: 'ours',
      }),
      'GitFailed',
    );
  });
});

describe('conflict.resolve', () => {
  function setup(type: ConflictEntry['type'] = 'file') {
    const r = repo();
    const fs = new InMemoryFileSystem();
    fs.seed({ '/repo/dir/file.txt': '<<<<<<< a\nx\n=======\ny\n>>>>>>> b\n' });
    const calls: string[] = [];
    const list = [entry('dir/file.txt', type), entry('other.txt')];
    return { r, fs, calls, list, h: handler('conflict.resolve', conflictPorts(list, calls), fs) };
  }

  it('writes the text exactly (CRLF, unicode), then marks the path resolved', async () => {
    const { r, fs, calls, h } = setup();
    expect(h.describe({ path: 'p', content: { kind: 'delete' } }).fallback).toBe('Resolve p');
    const out = expectOk(
      await h.execute(r.ctx(), {
        path: 'dir/file.txt',
        content: { kind: 'text', text: 'a\r\nü ✓\r\n' },
      }),
    );
    expect(out).toEqual({ paths: ['dir/file.txt'], remaining: 1 });
    expect(fs.peekText('/repo/dir/file.txt')).toBe('a\r\nü ✓\r\n');
    expect(calls).toEqual(['mark dir/file.txt']);
  });

  it('creates a missing parent directory and deletes for a deletion', async () => {
    const { r, fs, h } = setup();
    const list2 = [entry('new/dir/f.txt'), entry('other.txt')];
    const h2 = handler('conflict.resolve', conflictPorts(list2, []), fs);
    expectOk(
      await h2.execute(r.ctx(), { path: 'new/dir/f.txt', content: { kind: 'text', text: 'n' } }),
    );
    expect(fs.peekText('/repo/new/dir/f.txt')).toBe('n');
    expectOk(await h.execute(r.ctx(), { path: 'dir/file.txt', content: { kind: 'delete' } }));
    expect(fs.peek('/repo/dir/file.txt')).toBeUndefined();
  });

  it('refuses without a file system, for paths not conflicted and for link conflicts', async () => {
    const { r, list, calls, h } = setup('symlink');
    expectErr(
      await handler('conflict.resolve', conflictPorts(list, calls)).execute(r.ctx(), {
        path: 'dir/file.txt',
        content: { kind: 'delete' },
      }),
      'Unsupported',
    );
    expectErr(await h.execute(r.ctx(), { path: 'nope', content: { kind: 'delete' } }), 'NotFound');
    expectErr(
      await h.execute(r.ctx(), { path: 'dir/file.txt', content: { kind: 'text', text: 'x' } }),
      'PreconditionFailed',
    );
    expectOk(await h.execute(r.ctx(), { path: 'dir/file.txt', content: { kind: 'delete' } }));
    const fs = new InMemoryFileSystem();
    expectErr(
      await handler('conflict.resolve', undefined, fs).execute(r.ctx(), {
        path: 'x',
        content: { kind: 'delete' },
      }),
      'Unsupported',
    );
  });

  it('refuses a path whose directory resolves outside the worktree', async () => {
    const r = repo();
    const fs = new InMemoryFileSystem();
    fs.seedDir('/repo');
    fs.seedDir('/elsewhere');
    fs.symlink('/repo/dir', '/elsewhere');
    const list = [entry('dir/f.txt')];
    const h = handler('conflict.resolve', conflictPorts(list, []), fs);
    expectErr(
      await h.execute(r.ctx(), { path: 'dir/f.txt', content: { kind: 'text', text: 'x' } }),
      'InvalidArgument',
    );
    expect(fs.peek('/elsewhere/f.txt')).toBeUndefined();
  });

  it('passes file system failures through, writing nothing further', async () => {
    const { r, fs, calls, h } = setup();
    fs.failNext('writeFileAtomic', fakeError('Io'));
    expectErr(
      await h.execute(r.ctx(), { path: 'dir/file.txt', content: { kind: 'text', text: 'x' } }),
      'Io',
    );
    fs.failNext('remove', fakeError('Io'));
    expectErr(
      await h.execute(r.ctx(), { path: 'dir/file.txt', content: { kind: 'delete' } }),
      'Io',
    );
    fs.failNext('realpath', fakeError('Io'));
    expectErr(
      await h.execute(r.ctx(), { path: 'dir/file.txt', content: { kind: 'delete' } }),
      'Io',
    );
    fs.failNext('mkdirp', fakeError('Io'));
    expectErr(
      await h.execute(r.ctx(), { path: 'dir/file.txt', content: { kind: 'text', text: 'x' } }),
      'Io',
    );
    expect(calls).toEqual([]);
    const bare = new FakeRepo({ bare: true });
    bare.commit('a');
    expectErr(
      await h.execute(bare.ctx(), { path: 'dir/file.txt', content: { kind: 'delete' } }),
      'PreconditionFailed',
    );
  });
});

describe('conflict.markResolved', () => {
  it('warns about leftover markers in text files (best effort) and stages the paths', async () => {
    const r = repo();
    const fs = new InMemoryFileSystem();
    fs.seed({
      '/repo/marked.txt': 'a\n<<<<<<< HEAD\nb\n=======\nc\n>>>>>>> x\n',
      '/repo/clean.txt': 'resolved\n',
    });
    const calls: string[] = [];
    const list = [
      entry('marked.txt'),
      entry('clean.txt'),
      entry('gone.txt'),
      entry('sub', 'submodule'),
    ];
    const h = handler('conflict.markResolved', conflictPorts(list, calls), fs);
    expect(h.describe({ paths: ['a', 'b'] }).fallback).toBe('Mark 2 file(s) resolved');
    const w = expectOk(
      await h.preconditions(r.ctx(), { paths: ['marked.txt', 'clean.txt', 'gone.txt', 'sub'] }),
    );
    expect(w).toEqual([
      expect.objectContaining({ code: 'conflict.markersRemain', details: { paths: 'marked.txt' } }),
    ]);
    expect(expectOk(await h.preconditions(r.ctx(), { paths: ['clean.txt'] }))).toEqual([]);
    expectErr(await h.preconditions(r.ctx(), { paths: ['zzz'] }), 'NotFound');
    expect(expectOk(await h.execute(r.ctx(), { paths: ['clean.txt'] }))).toEqual({
      paths: ['clean.txt'],
      remaining: 3,
    });
    fs.failNext('stat', fakeError('Cancelled'));
    expectErr(await h.preconditions(r.ctx(), { paths: ['marked.txt'] }), 'Cancelled');
    fs.failNext('stat', fakeError('Io'));
    expect(expectOk(await h.preconditions(r.ctx(), { paths: ['marked.txt'] }))).toEqual([]);
  });

  it('skips the marker check without a file system, and checks its own preconditions', async () => {
    const r = repo();
    const list = [entry('a')];
    const h = handler('conflict.markResolved', conflictPorts(list, []));
    expect(expectOk(await h.preconditions(r.ctx(), { paths: ['a'] }))).toEqual([]);
    expectErr(
      await h.preconditions(new FakeRepo({ bare: true }).ctx(), { paths: ['a'] }),
      'PreconditionFailed',
    );
    expectErr(
      await handler('conflict.markResolved').preconditions(r.ctx(), { paths: ['a'] }),
      'Unsupported',
    );
    expectErr(
      await handler('conflict.markResolved').execute(r.ctx(), { paths: ['a'] }),
      'Unsupported',
    );
    const failing = fakePorts({
      conflicts: {
        list: () => Promise.resolve({ ok: false, error: fakeError('Io') }),
        markResolved: () => Promise.resolve({ ok: false, error: fakeError('GitFailed') }),
      },
    });
    expectErr(
      await handler('conflict.markResolved', failing).preconditions(r.ctx(), { paths: ['a'] }),
      'Io',
    );
    expectErr(
      await handler('conflict.markResolved', failing).execute(r.ctx(), { paths: ['a'] }),
      'GitFailed',
    );
  });
});
