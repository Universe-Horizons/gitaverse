/** Contract of `BlamePort` (port-generic: only domain, kernel, testing and vitest). */
import { expect, it } from 'vitest';

import {
  unsafeRepoRelativePath,
  unsafeRevspec,
  type Oid,
  type RepositoryInfo,
} from '@git-averse/domain';
import type { AppError, Result, ResultStream, StreamSummary } from '@git-averse/kernel';
import { defineContract, type ContractScenarioName } from '@git-averse/testing';

import type { BlameHunk, BlamePort } from '../types.js';

/** What a binding's `make(scenario)` returns (same shape as the read contracts' subject). */
export interface BlameSubject {
  readonly port: BlamePort;
  readonly info: RepositoryInfo;
  oid(label: string): Oid;
  dispose?(): Promise<void>;
}

const path = unsafeRepoRelativePath;
const rev = unsafeRevspec;

const scenarios: readonly ContractScenarioName[] = [
  'basic',
  'tracked-branch',
  'detached',
  'bare',
  'shallow',
  'worktrees',
  'sha256',
  'unicode-paths',
  'crlf',
  'octopus',
  'orphan',
  'binary',
  'renames',
  'empty',
];

async function collect(
  s: ResultStream<BlameHunk>,
): Promise<{ items: BlameHunk[]; completion: Result<StreamSummary> }> {
  const items: BlameHunk[] = [];
  for await (const h of s) items.push(h);
  return { items, completion: await s.completion };
}

async function hunksOf(s: ResultStream<BlameHunk>): Promise<BlameHunk[]> {
  const { items, completion } = await collect(s);
  if (!completion.ok) throw new Error(`blame failed: ${completion.error.code}`);
  expect(completion.value).toEqual({ count: items.length, partial: false });
  return items;
}

function errorOf(r: Result<StreamSummary>): AppError {
  if (r.ok) throw new Error('expected an error');
  return r.error;
}

/** Hunks cover lines 1..n exactly once, in order, with consistent counts. */
function expectWellFormed(hunks: readonly BlameHunk[], info: RepositoryInfo): void {
  let next = 1;
  for (const h of hunks) {
    expect(h.finalStart).toBe(next);
    expect(h.lineCount).toBeGreaterThanOrEqual(1);
    expect(h.lines).toHaveLength(h.lineCount);
    expect(h.origStart).toBeGreaterThanOrEqual(1);
    expect(h.oid).toHaveLength(info.objectFormat === 'sha256' ? 64 : 40);
    expect(h.author.time).toBeGreaterThan(0);
    expect(h.committer.time).toBeGreaterThan(0);
    expect(h.path.length).toBeGreaterThan(0);
    expect(h.previous === undefined || !h.boundary).toBe(true);
    next += h.lineCount;
  }
}

export const blameContract = defineContract<BlamePort, BlameSubject>('BlamePort', (make) => {
  it.each(scenarios)(
    '%s: README.md blames to a well-formed cover or fails cleanly',
    async (name) => {
      const s = await make(name);
      const { items, completion } = await collect(
        s.port.blame(s.info, rev('HEAD'), path('README.md'), {}),
      );
      if (completion.ok) {
        expectWellFormed(items, s.info);
      } else {
        expect(items).toEqual([]);
        expect(['NotFound', 'UnknownRevision']).toContain(errorOf(completion).code);
      }
    },
  );

  it('attributes a changed line to the commit that changed it', async () => {
    const s = await make('basic');
    const head = await hunksOf(s.port.blame(s.info, rev('HEAD'), path('README.md'), {}));
    expect(head).toHaveLength(1);
    expect(head[0]).toMatchObject({
      oid: s.oid('b'),
      finalStart: 1,
      lineCount: 1,
      summary: 'b',
      boundary: false,
      lines: ['hello world'],
      path: 'README.md',
      author: { name: 'Fixture User', email: 'fixture@example.com' },
    });
    expect(head[0]?.previous).toEqual({ oid: s.oid('a'), path: 'README.md' });
    const untouched = await hunksOf(s.port.blame(s.info, rev('HEAD'), path('src/index.ts'), {}));
    expect(untouched[0]).toMatchObject({ oid: s.oid('a'), boundary: true, lines: ['export {};'] });
    expect(untouched[0]?.previous).toBeUndefined();
  });

  it('blames an older revision (branch, ancestor expression, full id)', async () => {
    const s = await make('basic');
    for (const r of ['HEAD~2', s.oid('a'), 'feature~1']) {
      const h = await hunksOf(s.port.blame(s.info, rev(r), path('README.md'), {}));
      expect(h.map((x) => [x.oid, x.lines])).toEqual([[s.oid('a'), ['hello']]]);
    }
    const onFeature = await hunksOf(s.port.blame(s.info, rev('feature'), path('README.md'), {}));
    expect(onFeature[0]?.oid).toBe(s.oid('b'));
  });

  it('follows renames: hunks carry the file name at their commit', async () => {
    const s = await make('renames');
    const file = await hunksOf(s.port.blame(s.info, rev('HEAD'), path('new-name.txt'), {}));
    expect(file.every((h) => h.oid === s.oid('a') && h.path === 'old-name.txt')).toBe(true);
    expect(file.reduce((n, h) => n + h.lineCount, 0)).toBe(10);
    const dir = await hunksOf(s.port.blame(s.info, rev('HEAD'), path('renamed-dir/one.txt'), {}));
    expect(dir.every((h) => h.oid === s.oid('a') && h.path === 'dir/one.txt')).toBe(true);
  });

  it('unicode and spaced paths', async () => {
    const s = await make('unicode-paths');
    const cafe = await hunksOf(s.port.blame(s.info, rev('HEAD'), path('café.txt'), {}));
    expect(cafe[0]).toMatchObject({ oid: s.oid('b'), lines: ['accent changed'], path: 'café.txt' });
    for (const p of [
      '日本語/ファイル.md',
      'with space/file name.txt',
      '[glob]{set}.txt',
      'emoji-😀.txt',
    ]) {
      const h = await hunksOf(s.port.blame(s.info, rev('HEAD'), path(p), {}));
      expect(h[0]).toMatchObject({ oid: s.oid('a'), path: p });
    }
  });

  it('keeps the CR of CRLF files', async () => {
    const s = await make('crlf');
    const win = await hunksOf(s.port.blame(s.info, rev('HEAD'), path('windows.txt'), {}));
    expect(win.flatMap((h) => h.lines)).toEqual(['one\r', 'two\r', 'three\r']);
    const mixed = await hunksOf(s.port.blame(s.info, rev('HEAD'), path('mixed.txt'), {}));
    expect(mixed.flatMap((h) => h.lines)).toEqual(['one\r', 'two', 'three\r']);
  });

  it('sha256 repositories report 64 digit ids', async () => {
    const s = await make('sha256');
    const h = await hunksOf(s.port.blame(s.info, rev('HEAD'), path('README.md'), {}));
    expect(h[0]?.oid).toBe(s.oid('b'));
    expect(h[0]?.oid).toHaveLength(64);
  });

  it('a shallow boundary is reported as boundary', async () => {
    const s = await make('shallow');
    const head = await hunksOf(s.port.blame(s.info, rev('HEAD'), path('f.txt'), {}));
    expect(head).toHaveLength(1);
    expect(head[0]).toMatchObject({ oid: s.oid('s5'), boundary: false, lines: ['rev 5'] });
    const edge = await hunksOf(s.port.blame(s.info, rev('HEAD~1'), path('f.txt'), {}));
    expect(edge[0]).toMatchObject({ oid: s.oid('s4'), boundary: true, lines: ['rev 4'] });
  });

  it('works in a bare repository', async () => {
    const s = await make('bare');
    const { completion } = await collect(s.port.blame(s.info, rev('HEAD'), path('README.md'), {}));
    if (!completion.ok) expect(errorOf(completion).code).toBe('NotFound');
  });

  it('options do not change coverage of a plain file', async () => {
    const s = await make('basic');
    const base = await hunksOf(s.port.blame(s.info, rev('HEAD'), path('README.md'), {}));
    const all = await hunksOf(
      s.port.blame(s.info, rev('HEAD'), path('README.md'), {
        ignoreWhitespace: true,
        moves: true,
        copies: true,
      }),
    );
    expect(all).toEqual(base);
  });

  it('errors: missing path, unborn HEAD, unknown revision, directory, aborted signal', async () => {
    const s = await make('basic');
    const missing = await collect(s.port.blame(s.info, rev('HEAD'), path('nope.txt'), {}));
    expect(missing.items).toEqual([]);
    expect(errorOf(missing.completion).code).toBe('NotFound');
    const unknown = await collect(s.port.blame(s.info, rev('no-such-rev'), path('README.md'), {}));
    expect(errorOf(unknown.completion).code).toBe('UnknownRevision');
    const dir = await collect(s.port.blame(s.info, rev('HEAD'), path('src'), {}));
    expect(dir.completion.ok).toBe(false);
    const empty = await make('empty');
    const unborn = await collect(empty.port.blame(empty.info, rev('HEAD'), path('x'), {}));
    expect(unborn.completion.ok).toBe(false);
    const ac = new AbortController();
    ac.abort();
    const aborted = await collect(
      s.port.blame(s.info, rev('HEAD'), path('README.md'), {}, { signal: ac.signal }),
    );
    expect(errorOf(aborted.completion).code).toBe('Cancelled');
  });

  it('a path that is a hostile option is just a missing file', async () => {
    const s = await make('basic');
    for (const p of ['--output=/dev/null', '-p', ':(top)README.md', '*']) {
      const r = await collect(s.port.blame(s.info, rev('HEAD'), path(p), {}));
      expect(errorOf(r.completion).code).toBe('NotFound');
    }
  });

  it('cancel() ends the stream with Cancelled', async () => {
    const s = await make('basic');
    const stream = s.port.blame(s.info, rev('HEAD'), path('README.md'), {});
    stream.cancel();
    const { completion } = await collect(stream);
    expect(errorOf(completion).code).toBe('Cancelled');
  });
});
