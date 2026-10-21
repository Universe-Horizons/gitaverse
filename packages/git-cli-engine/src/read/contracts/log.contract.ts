/** Contract of `CommitLogPort` (details, search, ancestry). */
import { expect, it } from 'vitest';

import { unsafeOid, unsafeRevspec } from '@git-averse/domain';
import type { CommitLogPort, CommitQuery } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  abortedSignal,
  allScenarios,
  collect,
  drainOk,
  errCode,
  hexLength,
  unbornScenarios,
  unwrapOk,
  type ReadSubject,
} from './__fixtures__/support.js';

const rev = unsafeRevspec;

export const logContract = defineContract<CommitLogPort, ReadSubject<CommitLogPort>>(
  'CommitLogPort',
  (make) => {
    it.each(allScenarios)('%s: HEAD resolves and its details load', async (scenario) => {
      const { port, info } = await make(scenario);
      const head = await port.revParse(info, rev('HEAD'));
      if (unbornScenarios.has(scenario)) {
        expect(errCode(head)).toBe('UnknownRevision');
        expect(await drainOk(port.search(info, {}))).toEqual([]);
        return;
      }
      const oid = unwrapOk(head);
      expect(oid).toHaveLength(hexLength(info));
      const commit = unwrapOk(await port.commit(info, oid));
      expect(commit.oid).toBe(oid);
      expect(commit.tree).toHaveLength(hexLength(info));
      const listed = await drainOk(port.search(info, { limit: 1 }));
      expect(listed.map((c) => c.oid)).toEqual([oid]);
      expect(listed[0]?.parents).toEqual(commit.parents);
    });

    it('commit details: identities, times, message parts', async () => {
      const s = await make('basic');
      const c = unwrapOk(await s.port.commit(s.info, s.oid('c')));
      expect(c.parents).toEqual([s.oid('b')]);
      expect(c.subject).toBe('c');
      expect(c.body).toBe('');
      expect(c.author).toMatchObject({ name: 'Fixture User', email: 'fixture@example.com' });
      expect(c.committer).toMatchObject({ name: 'Fixture User', email: 'fixture@example.com' });
      expect(c.author.offsetMinutes).toBe(0);
      expect(Number.isInteger(c.author.time)).toBe(true);
    });

    it('commits keeps the requested order (duplicates included) and names a missing id', async () => {
      const s = await make('basic');
      const [a, b, c] = [s.oid('a'), s.oid('b'), s.oid('c')];
      const listed = unwrapOk(await s.port.commits(s.info, [a, c, b, a]));
      expect(listed.map((x) => x.subject)).toEqual(['a', 'c', 'b', 'a']);
      expect(unwrapOk(await s.port.commits(s.info, []))).toEqual([]);
      const missing = unsafeOid('0123456789abcdef0123456789abcdef01234567');
      const r = await s.port.commits(s.info, [a, missing]);
      expect(errCode(r)).toBe('NotFound');
      if (!r.ok) expect(JSON.stringify(r.error)).toContain(missing);
      expect(errCode(await s.port.commit(s.info, missing))).toBe('NotFound');
    });

    it('octopus and root commits have 4 and 0 parents', async () => {
      const s = await make('octopus');
      const m = unwrapOk(await s.port.commit(s.info, s.oid('octopus')));
      expect(m.parents).toEqual([s.oid('m'), s.oid('b1'), s.oid('b2'), s.oid('b3')]);
      expect(unwrapOk(await s.port.commit(s.info, s.oid('a'))).parents).toEqual([]);
    });

    it('search: newest first, limit/skip, refs and all', async () => {
      const s = await make('basic');
      const subjects = async (q: CommitQuery): Promise<string[]> =>
        (await drainOk(s.port.search(s.info, q))).map((c) => c.subject);
      expect(await subjects({})).toEqual(['c', 'b', 'a']);
      expect(await subjects({ limit: 2 })).toEqual(['c', 'b']);
      expect(await subjects({ skip: 1, limit: 1 })).toEqual(['b']);
      expect(await subjects({ refs: [rev('feature')] })).toEqual(['b', 'a']);
      expect(await subjects({ refs: 'all' })).toEqual(['c', 'b', 'a']);
    });

    it('search: message text (fixed and regex), authors, paths', async () => {
      const s = await make('renames');
      const subjects = async (q: CommitQuery): Promise<string[]> =>
        (await drainOk(s.port.search(s.info, q))).map((c) => c.subject);
      expect(await subjects({ text: 'rename' })).toEqual(['rename directory', 'rename file']);
      expect(await subjects({ text: 'rename d.r' })).toEqual([]);
      expect(await subjects({ text: 'rename d.r', grepRegex: true })).toEqual(['rename directory']);
      expect(await subjects({ text: 'file', textIn: ['message'] })).toEqual(['rename file']);
      expect(await subjects({ text: 'Fixture', textIn: ['author'] })).toHaveLength(3);
      expect(await subjects({ text: 'Fixture', textIn: ['message'] })).toEqual([]);
      expect(await subjects({ text: 'nobody', textIn: ['author', 'committer'] })).toEqual([]);
      expect(await subjects({ authors: ['^Fixture'] })).toHaveLength(3);
      expect(await subjects({ authors: ['^Nobody'] })).toEqual([]);
      expect(await subjects({ paths: [{ path: 'new-name.txt' }] })).toEqual(['rename file']);
    });

    it('search: pickaxe -S counts occurrences, -G matches changed lines', async () => {
      const s = await make('basic');
      const subjects = async (q: CommitQuery): Promise<string[]> =>
        (await drainOk(s.port.search(s.info, q))).map((c) => c.subject);
      expect(await subjects({ pickaxe: { text: 'world' } })).toEqual(['b']);
      expect(await subjects({ pickaxe: { text: '^# Gui', regex: true } })).toEqual(['c']);
      expect(await subjects({ pickaxe: { text: 'hello' } })).toEqual(['a']);
    });

    it('search: id prefix and date range', async () => {
      const s = await make('basic');
      const b = s.oid('b');
      const byPrefix = await drainOk(s.port.search(s.info, { shaPrefix: b.slice(0, 7) }));
      expect(byPrefix.map((c) => c.oid)).toEqual([b]);
      const upper = await drainOk(
        s.port.search(s.info, { shaPrefix: b.slice(0, 7).toUpperCase() }),
      );
      expect(upper.map((c) => c.oid)).toEqual([b]);
      const bTime = unwrapOk(await s.port.commit(s.info, b)).committer.time;
      const since = await drainOk(s.port.search(s.info, { since: bTime }));
      expect(since.map((c) => c.subject)).toEqual(['c', 'b']);
      const until = await drainOk(s.port.search(s.info, { until: bTime }));
      expect(until.map((c) => c.subject)).toEqual(['b', 'a']);
      const between = await drainOk(s.port.search(s.info, { since: bTime, until: bTime }));
      expect(between.map((c) => c.subject)).toEqual(['b']);
    });

    it('search: invalid queries are InvalidArgument; an unknown ref is UnknownRevision', async () => {
      const s = await make('basic');
      for (const q of [
        { shaPrefix: 'xyz' },
        { limit: -1 },
        { text: '(', grepRegex: true },
      ] satisfies CommitQuery[]) {
        expect(errCode((await collect(s.port.search(s.info, q))).completion)).toBe(
          'InvalidArgument',
        );
      }
      const unknown = await collect(s.port.search(s.info, { refs: [rev('no-such-ref')] }));
      expect(errCode(unknown.completion)).toBe('UnknownRevision');
    });

    it('revParse: names, relative revisions, tags; unknown is UnknownRevision', async () => {
      const s = await make('basic');
      expect(unwrapOk(await s.port.revParse(s.info, rev('main')))).toBe(s.oid('c'));
      expect(unwrapOk(await s.port.revParse(s.info, rev('HEAD~2')))).toBe(s.oid('a'));
      expect(unwrapOk(await s.port.revParse(s.info, rev('refs/heads/feature')))).toBe(s.oid('b'));
      expect(errCode(await s.port.revParse(s.info, rev('no-such-branch')))).toBe('UnknownRevision');
      expect(errCode(await s.port.revParse(s.info, rev('HEAD~10')))).toBe('UnknownRevision');
      const tags = await make('bare');
      expect(unwrapOk(await tags.port.revParse(tags.info, rev('v1.0.0')))).toBe(tags.oid('b'));
    });

    it('mergeBase and isAncestor; unrelated histories have no merge base', async () => {
      const s = await make('basic');
      expect(unwrapOk(await s.port.mergeBase(s.info, rev('main'), rev('feature')))).toBe(
        s.oid('b'),
      );
      expect(unwrapOk(await s.port.isAncestor(s.info, rev('feature'), rev('main')))).toBe(true);
      expect(unwrapOk(await s.port.isAncestor(s.info, rev('main'), rev('feature')))).toBe(false);
      expect(unwrapOk(await s.port.isAncestor(s.info, rev('main'), rev('main')))).toBe(true);
      expect(errCode(await s.port.mergeBase(s.info, rev('main'), rev('nope')))).toBe(
        'UnknownRevision',
      );
      const o = await make('orphan');
      expect(unwrapOk(await o.port.mergeBase(o.info, rev('main'), rev('orphan-branch')))).toBe(
        null,
      );
      expect(unwrapOk(await o.port.isAncestor(o.info, rev('main'), rev('orphan-branch')))).toBe(
        false,
      );
    });

    it('containingRefs per kind, sorted full names', async () => {
      const s = await make('basic');
      expect(unwrapOk(await s.port.containingRefs(s.info, s.oid('a'), 'branch'))).toEqual([
        'refs/heads/feature',
        'refs/heads/main',
      ]);
      expect(unwrapOk(await s.port.containingRefs(s.info, s.oid('c'), 'branch'))).toEqual([
        'refs/heads/main',
      ]);
      expect(unwrapOk(await s.port.containingRefs(s.info, s.oid('a'), 'tag'))).toEqual([]);
      const t = await make('tracked-branch');
      expect(unwrapOk(await t.port.containingRefs(t.info, t.oid('b'), 'remote'))).toEqual([
        'refs/remotes/origin/main',
      ]);
      const tags = await make('bare');
      expect(unwrapOk(await tags.port.containingRefs(tags.info, tags.oid('a'), 'tag'))).toEqual([
        'refs/tags/v1.0.0',
      ]);
    });

    it('an aborted signal is Cancelled', async () => {
      const s = await make('basic');
      const signal = abortedSignal();
      expect(errCode(await s.port.commit(s.info, s.oid('a'), { signal }))).toBe('Cancelled');
      expect(errCode(await s.port.revParse(s.info, rev('HEAD'), { signal }))).toBe('Cancelled');
      expect(errCode((await collect(s.port.search(s.info, {}, { signal }))).completion)).toBe(
        'Cancelled',
      );
    });
  },
);
