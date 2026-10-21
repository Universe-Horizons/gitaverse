import { afterEach, describe, expect, it } from 'vitest';

import { unsafeRepoRelativePath, unsafeRevspec } from '@git-averse/domain';
import { FormatSpec } from '@git-averse/git-cli-parsers';

import {
  drain,
  errCode,
  fakeInstallation,
  fakeRepo,
  unitEngine,
  unwrap,
  type UnitEngine,
} from './__fixtures__/helpers.js';

const path = unsafeRepoRelativePath;
const A = 'a'.repeat(40);
const B = 'b'.repeat(40);
const C = 'c'.repeat(40);
const format = FormatSpec.fileHistory(fakeInstallation().capabilities).format;

const entry = (
  oid: string,
  parents: string[],
  subject: string,
  status: string,
  ...paths: string[]
): string =>
  `\x1e${[oid, parents.join(' '), 'Ann', 'ann@example.com', '1700000000', '2023-11-14T22:13:20+00:00', subject].join('\0')}\0\n${status}\0${paths.map((p) => `${p}\0`).join('')}`;

describe('FileHistoryCli', () => {
  let u: UnitEngine;
  afterEach(async () => {
    await u.engine.dispose();
  });

  it('follow: --follow -M, limit and skip applied to the produced entries', async () => {
    u = unitEngine();
    u.spawner
      .on(['log'])
      .stdout([
        entry(C, [B], 'c', 'M', 'new.txt'),
        entry(B, [A], 'b', 'R100', 'old.txt', 'new.txt'),
        entry(A, [], 'a', 'A', 'old.txt'),
      ]);
    const h = await drain(
      u.engine.history.history(fakeRepo(), path('new.txt'), { follow: true, skip: 1, limit: 1 }),
    );
    expect(h.map((e) => [e.commit.subject, e.status, e.path, e.previousPath])).toEqual([
      ['b', 'R', 'new.txt', 'old.txt'],
    ]);
    expect(u.args(0)).toEqual([
      'log',
      '-z',
      '--name-status',
      `--format=${format}`,
      '--follow',
      '--find-renames',
      '--end-of-options',
      'HEAD',
      '--',
      'new.txt',
    ]);
    expect(u.spawner.calls[0]?.args).toContain('log.showSignature=false');
  });

  it('without follow: git pages with --max-count/--skip from a start revision', async () => {
    u = unitEngine();
    u.spawner.on(['log']).stdout(entry(A, [], 'a', 'A', 'x y.txt'));
    const h = await drain(
      u.engine.history.history(fakeRepo(), path('x y.txt'), {
        follow: false,
        limit: 5,
        skip: 2,
        since: unsafeRevspec('v1'),
      }),
    );
    expect(h).toHaveLength(1);
    expect(u.args(0)).toEqual([
      'log',
      '-z',
      '--name-status',
      `--format=${format}`,
      '--max-count=5',
      '--skip=2',
      '--end-of-options',
      'v1',
      '--',
      'x y.txt',
    ]);
  });

  it('an unborn HEAD is an empty history; an unknown start revision is not', async () => {
    u = unitEngine();
    const unknown =
      "fatal: ambiguous argument 'HEAD': unknown revision or path not in the working tree.\n";
    u.spawner.on(['log']).stderr(unknown).exit(128).times(2);
    const empty = u.engine.history.history(fakeRepo(), path('a'), { follow: true });
    expect(await drain(empty)).toEqual([]);
    expect(unwrap(await empty.completion).count).toBe(0);
    const bad = u.engine.history.history(fakeRepo(), path('a'), {
      follow: true,
      since: unsafeRevspec('HEAD'),
    });
    await drain(bad);
    expect(errCode(await bad.completion)).toBe('UnknownRevision');
  });

  it('validation, parse errors and cancellation', async () => {
    u = unitEngine();
    for (const [p, o] of [
      [path('a'), { follow: true, limit: -1 }],
      [path('a'), { follow: false, skip: 0.5 }],
      ['' as never, { follow: false }],
    ] as const) {
      const s = u.engine.history.history(fakeRepo(), p, o);
      await drain(s);
      expect(errCode(await s.completion)).toBe('InvalidArgument');
    }
    expect(u.spawner.calls).toHaveLength(0);
    u.spawner.on(['log']).stdout(`${entry(A, [], 'a', 'A', 'a')}\x1etruncated`);
    const broken = u.engine.history.history(fakeRepo(), path('a'), { follow: false });
    expect(await drain(broken)).toHaveLength(1);
    expect(errCode(await broken.completion)).toBe('ParseError');
    const ac = new AbortController();
    ac.abort();
    const aborted = u.engine.history.history(
      fakeRepo(),
      path('a'),
      { follow: false },
      { signal: ac.signal },
    );
    await drain(aborted);
    expect(errCode(await aborted.completion)).toBe('Cancelled');
  });
});
