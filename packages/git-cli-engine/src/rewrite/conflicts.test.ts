import { describe, expect, it } from 'vitest';

import { unsafeRepoRelativePath, type RepoRelativePath } from '@git-averse/domain';
import { AppError } from '@git-averse/kernel';

import {
  OID_A,
  OID_B,
  OID_C,
  fakeRewriteStack,
  sha,
  unmergedRecord,
} from './__fixtures__/fake-stack.js';
import { checkPaths, indexInfoRecords } from './conflicts.js';

const p = unsafeRepoRelativePath;
const enc = new TextEncoder();

const content =
  unmergedRecord('100644', OID_A, 1, 'f.txt') +
  unmergedRecord('100644', OID_B, 2, 'f.txt') +
  unmergedRecord('100644', OID_C, 3, 'f.txt');

describe('ConflictCli.list', () => {
  it('runs ls-files -u -z read-only and groups stages', async () => {
    const s = fakeRewriteStack();
    s.spawner
      .on(['ls-files'])
      .stdout(
        content +
          unmergedRecord('160000', sha('d'), 2, 'sub') +
          unmergedRecord('120000', sha('e'), 3, 'link'),
      );
    const r = await s.engine.conflicts.list(s.repo);
    expect(s.argvs()[0]).toEqual(['--literal-pathspecs', 'ls-files', '-u', '-z']);
    expect(s.envOf(0)['GIT_OPTIONAL_LOCKS']).toBe('0');
    expect(r.ok && r.value.map((e) => [e.path, e.kind, e.type])).toEqual([
      ['f.txt', 'bothModified', 'file'],
      ['sub', 'addedByUs', 'submodule'],
      ['link', 'addedByThem', 'symlink'],
    ]);
  });

  it('reports a parse error', async () => {
    const s = fakeRewriteStack();
    s.spawner.on(['ls-files']).stdout('garbage');
    const r = await s.engine.conflicts.list(s.repo);
    expect(r.ok ? 'ok' : r.error.code).toBe('ParseError');
  });
});

describe('ConflictCli.stages', () => {
  it('reads each stage by object id through the pool, capping at maxBytes', async () => {
    const s = fakeRewriteStack();
    s.spawner.on(['ls-files', '-u', '-z']).stdout(content);
    s.pool.add({ oid: OID_A, type: 'blob', body: enc.encode('base\n') });
    s.pool.add({ oid: OID_B, type: 'blob', body: enc.encode('ours ours\n') });
    s.pool.add({ oid: OID_C, type: 'blob', body: enc.encode('t\n') });
    const r = await s.engine.conflicts.stages(s.repo, p('f.txt'), { maxBytes: 4 });
    expect(s.argvs()[0]).toEqual(['--literal-pathspecs', 'ls-files', '-u', '-z', '--', 'f.txt']);
    expect(s.pool.requests).toEqual([`read ${OID_A} 4`, `read ${OID_B} 4`, `read ${OID_C} 4`]);
    expect(r).toEqual({
      ok: true,
      value: {
        path: 'f.txt',
        kind: 'bothModified',
        type: 'file',
        base: { mode: '100644', oid: OID_A, size: 5, bytes: enc.encode('base'), truncated: true },
        ours: { mode: '100644', oid: OID_B, size: 10, bytes: enc.encode('ours'), truncated: true },
        theirs: { mode: '100644', oid: OID_C, size: 2, bytes: enc.encode('t\n'), truncated: false },
      },
    });
    expect(s.poolsCreated()).toBe(1);
    await s.engine.dispose();
    expect(s.pool.disposed).toBe(1);
  });

  it('gives submodule stages without reading and omits missing stages', async () => {
    const s = fakeRewriteStack();
    s.spawner
      .on(['ls-files'])
      .stdout(
        unmergedRecord('160000', OID_A, 1, 'sub') + unmergedRecord('160000', OID_B, 3, 'sub'),
      );
    const r = await s.engine.conflicts.stages(s.repo, p('sub'));
    expect(r).toEqual({
      ok: true,
      value: {
        path: 'sub',
        kind: 'deletedByUs',
        type: 'submodule',
        base: { mode: '160000', oid: OID_A, size: 0, bytes: new Uint8Array(), truncated: false },
        theirs: { mode: '160000', oid: OID_B, size: 0, bytes: new Uint8Array(), truncated: false },
      },
    });
    expect(s.pool.requests).toEqual([]);
  });

  it('NotFound for a path without conflict, also when only a sub-path conflicts', async () => {
    const s = fakeRewriteStack();
    s.spawner
      .on(['ls-files'])
      .stdout(unmergedRecord('100644', OID_A, 2, 'dir/f'))
      .persist();
    const r = await s.engine.conflicts.stages(s.repo, p('dir'));
    expect(r.ok ? 'ok' : r.error.code).toBe('NotFound');
    if (!r.ok) expect(r.error.message.params).toEqual({ path: 'dir' });
  });

  it('propagates pool errors per stage and refuses bad input', async () => {
    for (const missing of [OID_A, OID_B, OID_C]) {
      const s = fakeRewriteStack();
      s.spawner.on(['ls-files']).stdout(content);
      for (const oid of [OID_A, OID_B, OID_C]) {
        if (oid !== missing) s.pool.add({ oid, type: 'blob', body: enc.encode('x') });
      }
      const r = await s.engine.conflicts.stages(s.repo, p('f.txt'));
      expect(r.ok ? 'ok' : r.error.code).toBe('NotFound');
    }
    const io = fakeRewriteStack();
    io.spawner.on(['ls-files']).stdout(content);
    io.pool.failures.push(AppError.create({ code: 'Io', message: { key: 'k', fallback: 'f' } }));
    const failed = await io.engine.conflicts.stages(io.repo, p('f.txt'));
    expect(failed.ok ? 'ok' : failed.error.code).toBe('Io');
    const s = fakeRewriteStack();
    for (const bad of [-1, 1.5, Number.NaN]) {
      const r = await s.engine.conflicts.stages(s.repo, p('f.txt'), { maxBytes: bad });
      expect(r.ok ? 'ok' : r.error.code).toBe('InvalidArgument');
    }
    const r2 = await s.engine.conflicts.stages(s.repo, '../x' as RepoRelativePath);
    expect(r2.ok ? 'ok' : r2.error.code).toBe('InvalidArgument');
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('propagates a listing failure', async () => {
    const s = fakeRewriteStack();
    s.spawner.on(['ls-files']).stderr('fatal: index file corrupt\n').exit(128);
    const r = await s.engine.conflicts.stages(s.repo, p('f.txt'));
    expect(r.ok ? 'ok' : r.error.code).toBe('Io');
  });
});

describe('ConflictCli.takeSide', () => {
  it('writes index-info records on stdin, checks out kept files, removes deleted ones', async () => {
    const s = fakeRewriteStack();
    s.spawner
      .on(['ls-files'])
      .stdout(
        content +
          unmergedRecord('100644', OID_A, 1, 'gone.txt') +
          unmergedRecord('100644', OID_C, 3, 'gone.txt') +
          unmergedRecord('160000', OID_A, 2, 'sub') +
          unmergedRecord('160000', OID_B, 3, 'sub'),
      );
    s.spawner.on(['update-index']);
    s.spawner.on(['checkout']);
    s.fs.seed({ '/work/my repo/gone.txt': 'x' });
    const r = await s.engine.conflicts.takeSide(
      s.repo,
      [p('f.txt'), p('gone.txt'), p('sub'), p('f.txt')],
      'ours',
    );
    expect(r).toEqual({ ok: true, value: undefined });
    expect(s.argvs()[1]).toEqual(['--literal-pathspecs', 'update-index', '-z', '--index-info']);
    const nul = '0'.repeat(40);
    expect(s.stdinOf(1)).toBe(
      `0 ${nul}\tf.txt\x00100644 ${OID_B} 0\tf.txt\0` +
        `0 ${nul}\tgone.txt\0` +
        `0 ${nul}\tsub\x00160000 ${OID_A} 0\tsub\0`,
    );
    expect(s.argvs()[2]).toEqual(['--literal-pathspecs', 'checkout', '--', 'f.txt']);
    expect(s.fs.peek('/work/my repo/gone.txt')).toBeUndefined();
  });

  it('theirs side; sha256 null ids; a directory in the way is left alone', async () => {
    const s = fakeRewriteStack();
    const repo = { ...s.repo, objectFormat: 'sha256' as const };
    s.spawner.on(['ls-files']).stdout(unmergedRecord('100644', OID_A, 2, 'd'));
    s.spawner.on(['update-index']);
    s.fs.seedDir('/work/my repo/d');
    const r = await s.engine.conflicts.takeSide(repo, [p('d')], 'theirs');
    expect(r.ok).toBe(true);
    expect(s.stdinOf(1)).toBe(`0 ${'0'.repeat(64)}\td\0`);
    expect(s.argvs()).toHaveLength(2);
  });

  it('nothing changes when one path is not conflicted', async () => {
    const s = fakeRewriteStack();
    s.spawner.on(['ls-files']).stdout(content);
    const r = await s.engine.conflicts.takeSide(s.repo, [p('f.txt'), p('README')], 'theirs');
    expect(r.ok ? 'ok' : r.error.code).toBe('NotFound');
    expect(s.argvs()).toHaveLength(1);
  });

  it('lists everything when given many paths', async () => {
    const s = fakeRewriteStack();
    const paths = Array.from({ length: 70 }, (_, i) => `f${String(i)}`);
    s.spawner
      .on(['ls-files'])
      .stdout(paths.map((x) => unmergedRecord('100644', OID_B, 2, x)).join(''));
    s.spawner.on(['update-index']);
    s.spawner.on(['checkout']);
    const r = await s.engine.conflicts.takeSide(s.repo, paths.map(p), 'ours');
    expect(r.ok).toBe(true);
    expect(s.argvs()[0]).toEqual(['--literal-pathspecs', 'ls-files', '-u', '-z']);
  });

  it('refuses bad input, bare repositories, and reports failing steps', async () => {
    const s = fakeRewriteStack();
    for (const [paths, side] of [
      [[], 'ours'],
      ['f' as never, 'ours'],
      [[p('f')], 'mine' as never],
      [['/abs' as RepoRelativePath], 'ours'],
      [[7 as never], 'ours'],
    ] as const) {
      const r = await s.engine.conflicts.takeSide(s.repo, paths, side);
      expect(r.ok ? 'ok' : r.error.code).toBe('InvalidArgument');
    }
    const bare = fakeRewriteStack({ bare: true });
    const b = await bare.engine.conflicts.takeSide(bare.repo, [p('f')], 'ours');
    expect(b.ok ? 'ok' : b.error.code).toBe('PreconditionFailed');

    const u = fakeRewriteStack();
    u.spawner.on(['ls-files']).stdout(content).persist();
    u.spawner
      .on(['update-index'])
      .stderr('fatal: Unable to create index.lock: File exists\n')
      .exit(128);
    expect((await u.engine.conflicts.takeSide(u.repo, [p('f.txt')], 'ours')).ok).toBe(false);
    u.spawner.on(['update-index']);
    u.spawner.on(['checkout']).stderr('error: boom\n').exit(1);
    expect((await u.engine.conflicts.takeSide(u.repo, [p('f.txt')], 'ours')).ok).toBe(false);

    const l = fakeRewriteStack();
    l.spawner.on(['ls-files']).stderr('fatal: x\n').exit(128);
    expect((await l.engine.conflicts.takeSide(l.repo, [p('f.txt')], 'ours')).ok).toBe(false);

    const rm = fakeRewriteStack();
    rm.spawner.on(['ls-files']).stdout(unmergedRecord('100644', OID_A, 3, 'g'));
    rm.spawner.on(['update-index']);
    rm.fs.seed({ '/work/my repo/g': 'x' });
    rm.fs.failNext('remove', 'Io');
    const r = await rm.engine.conflicts.takeSide(rm.repo, [p('g')], 'ours');
    expect(r.ok ? 'ok' : r.error.code).toBe('Io');
  });
});

describe('ConflictCli.markResolved', () => {
  it('git add -A -- paths', async () => {
    const s = fakeRewriteStack();
    s.spawner.on(['add']);
    const r = await s.engine.conflicts.markResolved(s.repo, [p('a b'), p('-dash')]);
    expect(r).toEqual({ ok: true, value: undefined });
    expect(s.argvs()[0]).toEqual(['--literal-pathspecs', 'add', '-A', '--', 'a b', '-dash']);
  });

  it('refuses bad input and bare repositories; reports git failures', async () => {
    const s = fakeRewriteStack();
    expect((await s.engine.conflicts.markResolved(s.repo, [])).ok).toBe(false);
    const bare = fakeRewriteStack({ bare: true });
    const b = await bare.engine.conflicts.markResolved(bare.repo, [p('x')]);
    expect(b.ok ? 'ok' : b.error.code).toBe('PreconditionFailed');
    s.spawner.on(['add']).stderr("fatal: pathspec 'x' did not match any files\n").exit(128);
    const r = await s.engine.conflicts.markResolved(s.repo, [p('x')]);
    expect(r.ok ? 'ok' : r.error.code).toBe('NotFound');
  });
});

describe('helpers', () => {
  it('checkPaths deduplicates and keeps order', () => {
    expect(checkPaths([p('b'), p('a'), p('b')])).toEqual({ ok: true, value: ['b', 'a'] });
  });

  it('indexInfoRecords removes then sets stage 0', () => {
    expect(indexInfoRecords('x', undefined, '0')).toBe('0 0\tx\0');
    expect(indexInfoRecords('x', { mode: '100755', oid: OID_A }, '0')).toBe(
      `0 0\tx\x00100755 ${OID_A} 0\tx\0`,
    );
  });
});
