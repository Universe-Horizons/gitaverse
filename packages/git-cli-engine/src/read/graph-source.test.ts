import { afterEach, describe, expect, it } from 'vitest';

import { oidFromBytes, unsafeRevspec } from '@git-averse/domain';
import { FormatSpec } from '@git-averse/git-cli-parsers';
import type { GraphQuery } from '@git-averse/ports';

import {
  drain,
  errCode,
  fakeInstallation,
  fakeRepo,
  unitEngine,
  unwrap,
} from './__fixtures__/helpers.js';

const rev = unsafeRevspec;
const A = 'a'.repeat(40);
const B = 'b'.repeat(40);
const C = 'c'.repeat(40);
const D = 'd'.repeat(40);

/** One `log -z --format=<graph>` record. */
const record = (oid: string, parents: string[], subject: string, time = 1700000000): string =>
  `\x1e${[oid, parents.join(' '), String(time), 'Ann', 'ann@example.com', subject].join('\0')}\0`;

const graphFormat = FormatSpec.graph(fakeInstallation().capabilities).format;
const q = (extra: Partial<GraphQuery> = {}): GraphQuery => ({
  include: [rev('HEAD')],
  exclude: [],
  order: 'topo',
  ...extra,
});

describe('GraphSourceCli', () => {
  let cleanup: (() => Promise<void>) | undefined;
  afterEach(async () => {
    await cleanup?.();
  });

  it('builds the minimal walk and parses records into one batch', async () => {
    const u = unitEngine();
    cleanup = () => u.engine.dispose();
    u.spawner.on(['log']).stdout([record(C, [B], 'c'), record(B, [A], 'b'), record(A, [], 'a')]);
    const batches = await drain(u.engine.graph.stream(fakeRepo(), q()));
    expect(u.args(0)).toEqual([
      'log',
      '-z',
      `--format=${graphFormat}`,
      '--topo-order',
      '--end-of-options',
      'HEAD',
      '--',
    ]);
    expect(u.spawner.calls[0]?.args).toContain('log.showSignature=false');
    expect(u.spawner.calls[0]?.spec.env['GIT_OPTIONAL_LOCKS']).toBe('0');
    expect(batches).toHaveLength(1);
    const b = batches[0];
    expect(b?.count).toBe(3);
    expect(b?.subjects).toEqual(['c', 'b', 'a']);
    expect(unwrap(oidFromBytes(b?.oids.subarray(0, 20) ?? new Uint8Array()))).toBe(C);
    expect([...(b?.parentOffsets ?? [])]).toEqual([0, 1, 2, 2]);
  });

  it('composes every option: date order, first parent, paging, dates, authors, excludes, pathspec magic', async () => {
    const u = unitEngine();
    cleanup = () => u.engine.dispose();
    u.spawner.on(['log']).stdout('');
    await drain(
      u.engine.graph.stream(
        fakeRepo(),
        q({
          include: [rev('main'), rev('topic')],
          exclude: [rev('origin/main')],
          order: 'date',
          firstParent: true,
          limit: 50,
          skip: 10,
          since: 1600000000,
          until: 1700000000,
          authors: ['Ann', 'Bob'],
          paths: [{ path: 'src', magic: 'glob' }, { path: 'a b.txt' }],
        }),
      ),
    );
    expect(u.args(0)).toEqual([
      'log',
      '-z',
      `--format=${graphFormat}`,
      '--date-order',
      '--first-parent',
      '--max-count=50',
      '--skip=10',
      '--since=@1600000000',
      '--until=@1700000000',
      '--extended-regexp',
      '--author=Ann',
      '--author=Bob',
      '--end-of-options',
      'main',
      'topic',
      '^origin/main',
      '--',
      ':(glob)src',
      ':(literal)a b.txt',
    ]);
    // Pathspec magic drops the global --literal-pathspecs.
    expect(u.spawner.calls[0]?.args).not.toContain('--literal-pathspecs');
  });

  it('keeps --literal-pathspecs for plain paths and sends skip 0 as nothing', async () => {
    const u = unitEngine();
    cleanup = () => u.engine.dispose();
    u.spawner.on(['log']).stdout('');
    await drain(u.engine.graph.stream(fakeRepo(), q({ skip: 0, paths: [{ path: '*.ts' }] })));
    expect(u.spawner.calls[0]?.args).toContain('--literal-pathspecs');
    expect(u.args(0)).toEqual([
      'log',
      '-z',
      `--format=${graphFormat}`,
      '--topo-order',
      '--end-of-options',
      'HEAD',
      '--',
      '*.ts',
    ]);
  });

  it('first parent keeps one parent per commit and the merge flag', async () => {
    const u = unitEngine();
    cleanup = () => u.engine.dispose();
    u.spawner.on(['log']).stdout(record(D, [C, B], 'merge'));
    const [b] = await drain(u.engine.graph.stream(fakeRepo(), q({ firstParent: true })));
    expect(b?.isMerge[0]).toBe(1);
    expect([...(b?.parentOffsets ?? [])]).toEqual([0, 1]);
  });

  it('batches by the configured size; sha256 ids are 32 bytes', async () => {
    const u = unitEngine({ graphBatchSize: 2 });
    cleanup = () => u.engine.dispose();
    const X = '1'.repeat(64);
    const Y = '2'.repeat(64);
    const Z = '3'.repeat(64);
    u.spawner.on(['log']).stdout([record(X, [Y], 'x'), record(Y, [Z], 'y'), record(Z, [], 'z')]);
    const batches = await drain(u.engine.graph.stream(fakeRepo({ objectFormat: 'sha256' }), q()));
    expect(batches.map((b) => b.count)).toEqual([2, 1]);
    expect(batches[0]?.oidLen).toBe(32);
  });

  it('an empty include and invalid options never spawn', async () => {
    const u = unitEngine();
    cleanup = () => u.engine.dispose();
    const empty = u.engine.graph.stream(fakeRepo(), q({ include: [] }));
    expect(await drain(empty)).toEqual([]);
    expect(unwrap(await empty.completion)).toEqual({ count: 0, partial: false });
    for (const bad of [{ limit: -1 }, { skip: 1.5 }, { since: Number.NaN }, { until: Infinity }]) {
      const s = u.engine.graph.stream(fakeRepo(), q(bad));
      await drain(s);
      expect(errCode(await s.completion)).toBe('InvalidArgument');
    }
    const dash = u.engine.graph.stream(fakeRepo(), q({ include: ['-x' as never] }));
    await drain(dash);
    expect(errCode(await dash.completion)).toBe('InvalidArgument');
    expect(u.spawner.calls).toHaveLength(0);
  });

  it('classifies git failures (unknown tip) and reports parse errors with partial results', async () => {
    const u = unitEngine({ graphBatchSize: 1 });
    cleanup = () => u.engine.dispose();
    u.spawner.on(['log']).stderr("fatal: bad revision 'nope'\n").exit(128);
    const bad = u.engine.graph.stream(fakeRepo(), q({ include: [rev('nope')] }));
    expect(await drain(bad)).toEqual([]);
    expect(errCode(await bad.completion)).toBe('UnknownRevision');

    u.spawner.on(['log']).stdout([record(C, [B], 'c'), 'garbage-without-sentinel\0']);
    const broken = u.engine.graph.stream(fakeRepo(), q());
    const got = await drain(broken);
    expect(got).toHaveLength(1);
    const done = await broken.completion;
    expect(errCode(done)).toBe('ParseError');
    if (!done.ok) expect(done.error.details['partial']).toBe(true);
  });

  it('a pre-aborted signal is Cancelled without spawning; cancel() kills a running walk', async () => {
    const u = unitEngine({ graphBatchSize: 1 });
    cleanup = () => u.engine.dispose();
    const ac = new AbortController();
    ac.abort();
    const aborted = u.engine.graph.stream(fakeRepo(), q(), { signal: ac.signal });
    await drain(aborted);
    expect(errCode(await aborted.completion)).toBe('Cancelled');
    expect(u.spawner.calls).toHaveLength(0);

    u.spawner
      .on(['log'])
      .stdout([record(C, [B], 'c'), record(B, [A], 'b')])
      .hang();
    const running = u.engine.graph.stream(fakeRepo(), q());
    for await (const batch of running) {
      expect(batch.count).toBe(1);
      break;
    }
    expect(errCode(await running.completion)).toBe('Cancelled');
    expect(u.spawner.calls[0]?.killed).toBe('tree');
  });
});
