import { afterEach, describe, expect, it } from 'vitest';

import { unsafeOid, unsafeRevspec, type Oid } from '@git-averse/domain';
import { FormatSpec } from '@git-averse/git-cli-parsers';
import { AppError } from '@git-averse/kernel';
import type { CommitQuery } from '@git-averse/ports';

import {
  dec,
  drain,
  errCode,
  fakeInstallation,
  fakeRepo,
  unitEngine,
  unwrap,
  type UnitEngine,
} from './__fixtures__/helpers.js';
import { ScriptedPool } from './__fixtures__/scripted-pool.js';

const rev = unsafeRevspec;
const A = unsafeOid('a'.repeat(40));
const B = unsafeOid('b'.repeat(40));
const C = unsafeOid('c'.repeat(40));
const T = 'e'.repeat(40);
const commitFormat = FormatSpec.commitFull(fakeInstallation().capabilities, {
  signatures: false,
}).format;

/** One full commit record (`FormatSpec.commitFull`, 13 fields). */
function record(
  oid: string,
  parents: string[],
  subject: string,
  o: { body?: string; author?: string; email?: string; committer?: string } = {},
): string {
  const date = '2023-11-14T22:13:20+00:00';
  return `\x1e${[
    oid,
    T,
    parents.join(' '),
    o.author ?? 'Ann',
    o.email ?? 'ann@example.com',
    '1700000000',
    date,
    o.committer ?? 'Cid',
    'cid@example.com',
    '1700000000',
    date,
    subject,
    o.body ?? '',
  ].join('\0')}\0`;
}

describe('CommitLogCli', () => {
  let u: UnitEngine;
  afterEach(async () => {
    await u.engine.dispose();
  });

  describe('commit/commits', () => {
    it('reads every id through one log --stdin, in request order with duplicates', async () => {
      u = unitEngine();
      u.spawner.on(['log']).stdout([record(B, [A], 'b'), record(A, [], 'a')]);
      const commits = unwrap(await u.engine.log.commits(fakeRepo(), [B, A, B]));
      expect(commits.map((c) => c.subject)).toEqual(['b', 'a', 'b']);
      expect(u.args(0)).toEqual([
        'log',
        '--no-walk=unsorted',
        '-z',
        `--format=${commitFormat}`,
        '--stdin',
      ]);
      expect(dec(u.spawner.calls[0]?.stdin ?? new Uint8Array())).toBe(`${B}\n${A}\n`);
      expect(commits[0]).toMatchObject({
        oid: B,
        tree: T,
        parents: [A],
        author: { name: 'Ann' },
        committer: { name: 'Cid' },
      });
    });

    it('commit() is a single-id commits(); no ids means no process', async () => {
      u = unitEngine();
      u.spawner
        .on(['log'])
        .stdout(record(C, [B], 'c', { body: 'body text\n\nSigned-off-by: X <x@y>' }));
      const c = unwrap(await u.engine.log.commit(fakeRepo(), C));
      expect(c.body).toContain('body text');
      expect(unwrap(await u.engine.log.commits(fakeRepo(), []))).toEqual([]);
      expect(u.spawner.calls).toHaveLength(1);
    });

    it('invalid ids are InvalidArgument without spawning', async () => {
      u = unitEngine();
      expect(errCode(await u.engine.log.commits(fakeRepo(), ['xyz' as Oid]))).toBe(
        'InvalidArgument',
      );
      expect(errCode(await u.engine.log.commit(fakeRepo(), '-x' as Oid))).toBe('InvalidArgument');
      expect(u.spawner.calls).toHaveLength(0);
    });

    it('a failing log names the first missing id via the object pool (NotFound)', async () => {
      const pool = new ScriptedPool().add({ oid: A, type: 'commit' });
      u = unitEngine({ pool });
      u.spawner.on(['log']).stderr(`fatal: bad object ${B}\n`).exit(128);
      const r = await u.engine.log.commits(fakeRepo(), [A, B]);
      expect(errCode(r)).toBe('NotFound');
      if (!r.ok) expect(r.error.message.params?.['oid']).toBe(B);
      expect(pool.requests).toEqual([`info ${A}`, `info ${B}`]);
    });

    it('a non-commit id is NotFound; an unexplained failure keeps the git error', async () => {
      const pool = new ScriptedPool().add({ oid: A, type: 'tree' });
      u = unitEngine({ pool });
      u.spawner.on(['log']).stderr('error: object is a tree\n').exit(128);
      expect(errCode(await u.engine.log.commit(fakeRepo(), A))).toBe('NotFound');
      pool.add({ oid: A, type: 'commit' });
      u.spawner.on(['log']).stderr('fatal: something odd\n').exit(128);
      expect(errCode(await u.engine.log.commit(fakeRepo(), A))).toBe('GitFailed');
    });

    it('pool failures other than a missing object propagate', async () => {
      const pool = new ScriptedPool();
      pool.failures.push(AppError.create({ code: 'Io', message: { key: 'k', fallback: 'pipe' } }));
      u = unitEngine({ pool });
      u.spawner.on(['log']).stderr(`fatal: bad object ${A}\n`).exit(128);
      expect(errCode(await u.engine.log.commit(fakeRepo(), A))).toBe('Io');
    });

    it('a log that omits a requested id is NotFound; garbage output is ParseError', async () => {
      const pool = new ScriptedPool().add({ oid: A, type: 'commit' });
      u = unitEngine({ pool });
      u.spawner.on(['log']).stdout(record(A, [], 'a'));
      expect(errCode(await u.engine.log.commits(fakeRepo(), [A, B]))).toBe('NotFound');
      u.spawner.on(['log']).stdout(record(A, [], 'a'));
      pool.add({ oid: B, type: 'commit' });
      expect(errCode(await u.engine.log.commits(fakeRepo(), [A, B]))).toBe('ParseError');
      u.spawner.on(['log']).stdout('not a record');
      expect(errCode(await u.engine.log.commit(fakeRepo(), A))).toBe('ParseError');
    });
  });

  describe('search', () => {
    const search = async (
      q: CommitQuery,
      stdout: string | string[] = '',
    ): Promise<readonly string[]> => {
      u = unitEngine();
      u.spawner.on(['log']).stdout(stdout);
      await drain(u.engine.log.search(fakeRepo(), q));
      return u.args(0);
    };
    const base = ['log', '-z', `--format=${commitFormat}`, '--date-order', '--extended-regexp'];

    it('defaults to HEAD with nothing else', async () => {
      expect(await search({})).toEqual([...base, '--end-of-options', 'HEAD', '--']);
    });

    it('maps message text (escaped), authors, pickaxe, dates and paging to git', async () => {
      expect(
        await search({
          text: 'fix (a.b)*',
          authors: ['^Ann', 'Bob'],
          pickaxe: { text: 'needle' },
          since: 10,
          until: 20,
          limit: 5,
          skip: 2,
          refs: [rev('main'), rev('topic')],
          paths: [{ path: 'src/x.ts' }],
        }),
      ).toEqual([
        ...base,
        '--grep=fix \\(a\\.b\\)\\*',
        '--author=^Ann',
        '--author=Bob',
        '-S',
        'needle',
        '--since=@10',
        '--until=@20',
        '--max-count=5',
        '--skip=2',
        '--end-of-options',
        'main',
        'topic',
        '--',
        'src/x.ts',
      ]);
    });

    it('a regex grep is passed as is; -G for a regex pickaxe; --all excludes internal refs', async () => {
      expect(
        await search({
          text: 'fix.*bug',
          grepRegex: true,
          pickaxe: { text: 'a+b', regex: true },
          refs: 'all',
        }),
      ).toEqual([
        ...base,
        '--grep=fix.*bug',
        '-G',
        'a+b',
        '--exclude=refs/git-averse/*',
        '--all',
        '--',
      ]);
    });

    it('author/committer text and id prefixes filter client-side, with limit/skip applied here', async () => {
      const args = await search(
        { text: 'Bob', textIn: ['author', 'committer'], limit: 1, skip: 1 },
        [
          record(C, [B], 'c', { author: 'Bob' }),
          record(B, [A], 'b', { author: 'Ann' }),
          record(A, [], 'a', { author: 'Ann', committer: 'Bob' }),
        ],
      );
      expect(args).toEqual([...base, '--end-of-options', 'HEAD', '--']);

      u = unitEngine();
      u.spawner
        .on(['log'])
        .stdout([
          record(C, [B], 'c', { author: 'Bob' }),
          record(B, [A], 'b', { author: 'Ann' }),
          record(A, [], 'a', { author: 'Ann', committer: 'Bob' }),
        ]);
      const hits = await drain(
        u.engine.log.search(fakeRepo(), {
          text: 'Bob',
          textIn: ['author', 'committer'],
          limit: 1,
          skip: 1,
        }),
      );
      expect(hits.map((h) => h.subject)).toEqual(['a']);
      await u.engine.dispose();

      u = unitEngine();
      u.spawner.on(['log']).stdout([record(C, [B], 'c'), record(B, [A], 'b')]);
      const prefixed = await drain(u.engine.log.search(fakeRepo(), { shaPrefix: 'BBB' }));
      expect(prefixed.map((h) => h.oid)).toEqual([B]);
    });

    it('stops git once the client-side limit is reached', async () => {
      u = unitEngine();
      u.spawner
        .on(['log'])
        .stdout([record(C, [B], 'c'), record(B, [A], 'b')])
        .hang();
      const s = u.engine.log.search(fakeRepo(), { shaPrefix: 'c', limit: 1 });
      expect((await drain(s)).map((h) => h.oid)).toEqual([C]);
      expect(unwrap(await s.completion)).toEqual({ count: 1, partial: false });
      await new Promise((resolve) => {
        setImmediate(resolve);
      });
      expect(u.spawner.calls[0]?.killed).toBe('tree');
    });

    it('validates queries before spawning', async () => {
      u = unitEngine();
      for (const q of [
        { shaPrefix: 'g' },
        { limit: -1 },
        { since: 1.5 },
        { text: '[', grepRegex: true },
        { pickaxe: { text: '(', regex: true } },
        { authors: ['('] },
        { text: '(', textIn: ['author'], grepRegex: true },
      ] satisfies CommitQuery[]) {
        const s = u.engine.log.search(fakeRepo(), q);
        await drain(s);
        expect(errCode(await s.completion)).toBe('InvalidArgument');
      }
      expect(u.spawner.calls).toHaveLength(0);
    });

    it('an unborn default HEAD is an empty result; an explicit unknown ref is not', async () => {
      u = unitEngine();
      const unknown =
        "fatal: ambiguous argument 'HEAD': unknown revision or path not in the working tree.\n";
      u.spawner.on(['log']).stderr(unknown).exit(128).times(2);
      const empty = u.engine.log.search(fakeRepo(), {});
      expect(await drain(empty)).toEqual([]);
      expect(unwrap(await empty.completion).count).toBe(0);
      const explicit = u.engine.log.search(fakeRepo(), { refs: [rev('HEAD')] });
      await drain(explicit);
      expect(errCode(await explicit.completion)).toBe('UnknownRevision');
    });
  });

  describe('revParse, mergeBase, isAncestor, containingRefs', () => {
    it('revParse peels to a commit; exit 1 is UnknownRevision', async () => {
      u = unitEngine();
      u.spawner.on(['rev-parse']).stdout(`${C}\n`);
      expect(unwrap(await u.engine.log.revParse(fakeRepo(), rev('v1.0')))).toBe(C);
      expect(u.args(0)).toEqual([
        'rev-parse',
        '--verify',
        '-q',
        '--end-of-options',
        'v1.0^{commit}',
      ]);
      u.spawner.on(['rev-parse']).exit(1);
      expect(errCode(await u.engine.log.revParse(fakeRepo(), rev('nope')))).toBe('UnknownRevision');
      u.spawner.on(['rev-parse']).stdout('garbage\n');
      expect(errCode(await u.engine.log.revParse(fakeRepo(), rev('x')))).toBe('InvalidArgument');
      expect(errCode(await u.engine.log.revParse(fakeRepo(), '-x' as never))).toBe(
        'InvalidArgument',
      );
    });

    it('mergeBase: an id, or null for exit 1; isAncestor: exit 0/1', async () => {
      u = unitEngine();
      u.spawner.on(['merge-base', '--end-of-options']).stdout(`${A}\n`);
      expect(unwrap(await u.engine.log.mergeBase(fakeRepo(), rev('a'), rev('b')))).toBe(A);
      expect(u.args(0)).toEqual(['merge-base', '--end-of-options', 'a^{commit}', 'b^{commit}']);
      u.spawner.on(['merge-base', '--end-of-options']).exit(1);
      expect(unwrap(await u.engine.log.mergeBase(fakeRepo(), rev('a'), rev('b')))).toBeNull();
      u.spawner.on(['merge-base', '--is-ancestor']).exit(0);
      u.spawner.on(['merge-base', '--is-ancestor']).exit(1);
      expect(unwrap(await u.engine.log.isAncestor(fakeRepo(), rev('a'), rev('b')))).toBe(true);
      expect(unwrap(await u.engine.log.isAncestor(fakeRepo(), rev('a'), rev('b')))).toBe(false);
      u.spawner.on(['merge-base']).stderr('fatal: Not a valid object name nope\n').exit(128);
      expect(errCode(await u.engine.log.isAncestor(fakeRepo(), rev('nope'), rev('b')))).toBe(
        'UnknownRevision',
      );
    });

    it('containingRefs: for-each-ref --contains per kind, skipping symrefs and internal refs', async () => {
      u = unitEngine();
      u.spawner
        .on(['for-each-ref'])
        .stdout(
          'refs/remotes/origin/HEAD\0refs/remotes/origin/main\nrefs/remotes/origin/main\0\nrefs/git-averse/x\0\n',
        );
      expect(unwrap(await u.engine.log.containingRefs(fakeRepo(), A, 'remote'))).toEqual([
        'refs/remotes/origin/main',
      ]);
      expect(u.args(0)).toEqual([
        'for-each-ref',
        '--format=%(refname)%00%(symref)',
        `--contains=${A}`,
        '--end-of-options',
        'refs/remotes/',
      ]);
      u.spawner.on(['for-each-ref']).stdout('');
      await u.engine.log.containingRefs(fakeRepo(), A, 'tag');
      expect(u.args(1).at(-1)).toBe('refs/tags/');
      expect(errCode(await u.engine.log.containingRefs(fakeRepo(), A, 'other' as never))).toBe(
        'InvalidArgument',
      );
      expect(errCode(await u.engine.log.containingRefs(fakeRepo(), 'x' as Oid, 'branch'))).toBe(
        'InvalidArgument',
      );
    });

    it('aborted signals are Cancelled before spawning', async () => {
      u = unitEngine();
      const ac = new AbortController();
      ac.abort();
      expect(
        errCode(await u.engine.log.revParse(fakeRepo(), rev('HEAD'), { signal: ac.signal })),
      ).toBe('Cancelled');
      expect(errCode(await u.engine.log.commit(fakeRepo(), A, { signal: ac.signal }))).toBe(
        'Cancelled',
      );
      expect(u.spawner.calls).toHaveLength(0);
    });
  });
});
