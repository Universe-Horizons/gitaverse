/** Contract of `FileHistoryPort`. */
import { expect, it } from 'vitest';

import { unsafeRepoRelativePath, unsafeRevspec } from '@git-averse/domain';
import type { FileHistoryPort } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  abortedSignal,
  allScenarios,
  collect,
  drainOk,
  errCode,
  hexLength,
  unbornScenarios,
  type ReadSubject,
} from './__fixtures__/support.js';

const path = unsafeRepoRelativePath;

export const historyContract = defineContract<FileHistoryPort, ReadSubject<FileHistoryPort>>(
  'FileHistoryPort',
  (make) => {
    it.each(allScenarios)('%s: README.md has a well-formed history', async (scenario) => {
      const { port, info } = await make(scenario);
      const h = await drainOk(port.history(info, path('README.md'), { follow: true }));
      if (unbornScenarios.has(scenario)) {
        expect(h).toEqual([]);
        return;
      }
      const times = h.map((e) => e.commit.author.time);
      // Newest first: fixture dates increase with every commit.
      expect([...times].sort((a, b) => b - a)).toEqual(times);
      for (const e of h) {
        expect(e.commit.oid).toHaveLength(hexLength(info));
        expect(['A', 'M', 'D', 'R', 'C', 'T']).toContain(e.status);
        expect(e.path).toBe('README.md');
        expect(e.previousPath).toBeUndefined();
      }
    });

    it('lists the commits that touched a file, newest first', async () => {
      const s = await make('basic');
      const h = await drainOk(s.port.history(s.info, path('README.md'), { follow: false }));
      expect(h.map((e) => [e.commit.subject, e.status, e.path])).toEqual([
        ['b', 'M', 'README.md'],
        ['a', 'A', 'README.md'],
      ]);
      expect(h[0]?.commit.oid).toBe(s.oid('b'));
      expect(h[0]?.commit.parents).toEqual([s.oid('a')]);
      expect(h[0]?.commit.author).toMatchObject({
        name: 'Fixture User',
        email: 'fixture@example.com',
      });
    });

    it('follows a rename to the old name; without follow the history stops there', async () => {
      const s = await make('renames');
      const followed = await drainOk(
        s.port.history(s.info, path('new-name.txt'), { follow: true }),
      );
      expect(followed.map((e) => [e.commit.subject, e.status, e.path, e.previousPath])).toEqual([
        ['rename file', 'R', 'new-name.txt', 'old-name.txt'],
        ['a', 'A', 'old-name.txt', undefined],
      ]);
      const plain = await drainOk(s.port.history(s.info, path('new-name.txt'), { follow: false }));
      expect(plain.map((e) => e.commit.subject)).toEqual(['rename file']);
      const dir = await drainOk(
        s.port.history(s.info, path('renamed-dir/one.txt'), { follow: true }),
      );
      expect(dir.map((e) => [e.status, e.path])).toEqual([
        ['R', 'renamed-dir/one.txt'],
        ['A', 'dir/one.txt'],
      ]);
    });

    it('limit, skip and a start revision', async () => {
      const s = await make('basic');
      const subjects = async (o: Parameters<FileHistoryPort['history']>[2]): Promise<string[]> =>
        (await drainOk(s.port.history(s.info, path('README.md'), o))).map((e) => e.commit.subject);
      expect(await subjects({ follow: true, limit: 1 })).toEqual(['b']);
      expect(await subjects({ follow: true, skip: 1 })).toEqual(['a']);
      expect(await subjects({ follow: false, since: unsafeRevspec('HEAD~2') })).toEqual(['a']);
    });

    it('unicode paths; an untouched path has no history; unborn HEAD is empty', async () => {
      const s = await make('unicode-paths');
      const cafe = await drainOk(s.port.history(s.info, path('café.txt'), { follow: true }));
      expect(cafe.map((e) => e.commit.subject)).toEqual(['b', 'a']);
      const spaces = await drainOk(
        s.port.history(s.info, path('with space/file name.txt'), { follow: false }),
      );
      expect(spaces.map((e) => e.commit.subject)).toEqual(['a']);
      expect(await drainOk(s.port.history(s.info, path('nope.txt'), { follow: false }))).toEqual(
        [],
      );
      const empty = await make('empty');
      expect(await drainOk(empty.port.history(empty.info, path('x'), { follow: true }))).toEqual(
        [],
      );
    });

    it('octopus: merge commits without a name-status entry are skipped', async () => {
      const s = await make('octopus');
      const h = await drainOk(s.port.history(s.info, path('one.txt'), { follow: false }));
      expect(h.map((e) => e.commit.subject)).toEqual(['b1']);
    });

    it('errors: unknown start revision, invalid limit, aborted signal', async () => {
      const s = await make('basic');
      const unknown = await collect(
        s.port.history(s.info, path('README.md'), { follow: false, since: unsafeRevspec('nope') }),
      );
      expect(errCode(unknown.completion)).toBe('UnknownRevision');
      const bad = await collect(
        s.port.history(s.info, path('README.md'), { follow: false, limit: 1.5 }),
      );
      expect(errCode(bad.completion)).toBe('InvalidArgument');
      const aborted = await collect(
        s.port.history(s.info, path('README.md'), { follow: true }, { signal: abortedSignal() }),
      );
      expect(errCode(aborted.completion)).toBe('Cancelled');
    });
  },
);
