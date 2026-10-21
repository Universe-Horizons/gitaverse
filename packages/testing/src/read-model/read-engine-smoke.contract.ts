/**
 * Smoke contract of the read side of a git engine on the `basic` scenario (git-fixtures):
 *
 *   a: README.md "hello\n", src/index.ts "export {};\n"
 *   b: README.md "hello world\n"            <- refs/heads/feature
 *   c: docs/guide.md "# Guide\n"            <- refs/heads/main, HEAD
 *
 * It is bound to `InMemoryReadModel` built by `scenarioBuilder` (unit) and built from
 * `RepoFixture.snapshot()` of the real scenario (integration), so the fake and real git agree on
 * the scenario. The full read contracts arrive with the CLI read engine (M-13, wave 4) and are
 * bound to the fake the same way.
 */
import { expect, it } from 'vitest';

import {
  oidFromBytes,
  unsafeRefName,
  unsafeRepoRelativePath,
  unsafeRevspec,
  type CommitSummary,
} from '@git-averse/domain';
import type { ReadEngine } from '@git-averse/ports';

import { drain, errCode, unwrapOk } from '../__fixtures__/helpers.js';
import { defineContract } from '../contract/define-contract.js';

const rev = unsafeRevspec;
const path = unsafeRepoRelativePath;
const text = (b: Uint8Array): string => new TextDecoder().decode(b);

export const readEngineSmokeContract = defineContract<ReadEngine>('ReadEngine smoke', (make) => {
  it('HEAD is the main branch at the newest commit', async () => {
    const { port, info } = await make('basic');
    const head = unwrapOk(await port.discovery.head(info));
    expect(head.kind).toBe('branch');
    expect(head.ref).toBe('refs/heads/main');
    expect(unwrapOk(await port.log.revParse(info, rev('HEAD')))).toBe(head.oid);
    expect(unwrapOk(await port.discovery.operationState(info))).toEqual({ kind: 'none' });
  });

  it('lists branches; feature is HEAD~1', async () => {
    const { port, info } = await make('basic');
    const refs = unwrapOk(await port.refs.list(info, { patterns: ['refs/heads/'] }));
    expect(refs.map((r) => r.name)).toEqual(['refs/heads/feature', 'refs/heads/main']);
    expect(refs.find((r) => r.name === 'refs/heads/main')?.isHead).toBe(true);
    expect(refs.find((r) => r.name === 'refs/heads/feature')?.oid).toBe(
      unwrapOk(await port.log.revParse(info, rev('HEAD~1'))),
    );
    const enriched = unwrapOk(
      await port.refs.enrich(info, [unsafeRefName('refs/heads/feature')], ['aheadBehindHead']),
    );
    expect(enriched[0]?.aheadBehindHead).toEqual({ ahead: 0, behind: 1 });
    expect(unwrapOk(await port.refs.stashes(info))).toEqual([]);
  });

  it('log: newest first, commit details, ancestry', async () => {
    const { port, info } = await make('basic');
    const all: CommitSummary[] = await drain(port.log.search(info, {}));
    expect(all.map((c) => c.subject)).toEqual(['c', 'b', 'a']);
    expect(all[0]?.parents).toEqual([all[1]?.oid]);
    expect(all[2]?.parents).toEqual([]);
    const oids = all.map((c) => c.oid);
    const full = unwrapOk(await port.log.commits(info, oids));
    expect(full.map((c) => c.subject)).toEqual(['c', 'b', 'a']);
    expect(full[0]?.author).toMatchObject({ name: 'Fixture User', email: 'fixture@example.com' });
    expect(full[0]?.tree).toMatch(/^[0-9a-f]{40}$/);
    const [c, b, a] = oids;
    if (a === undefined || b === undefined || c === undefined)
      throw new Error('3 commits expected');
    expect(unwrapOk(await port.log.mergeBase(info, rev('main'), rev('feature')))).toBe(b);
    expect(unwrapOk(await port.log.isAncestor(info, rev('feature'), rev('main')))).toBe(true);
    expect(unwrapOk(await port.log.isAncestor(info, rev('main'), rev('feature')))).toBe(false);
    expect(unwrapOk(await port.log.containingRefs(info, a, 'branch'))).toEqual([
      'refs/heads/feature',
      'refs/heads/main',
    ]);
    expect(unwrapOk(await port.log.containingRefs(info, c, 'branch'))).toEqual(['refs/heads/main']);
    expect(errCode(await port.log.revParse(info, rev('no-such-branch')))).toBe('UnknownRevision');
  });

  it('graph stream: three commits in one columnar batch', async () => {
    const { port, info } = await make('basic');
    const batches = await drain(
      port.graph.stream(info, { include: [rev('HEAD')], exclude: [], order: 'topo' }),
    );
    const count = batches.reduce((n, b) => n + b.count, 0);
    expect(count).toBe(3);
    const first = batches[0];
    if (first === undefined) throw new Error('no batch');
    expect(first.subjects[0]).toBe('c');
    expect(unwrapOk(oidFromBytes(first.oids.subarray(0, first.oidLen)))).toBe(
      unwrapOk(await port.log.revParse(info, rev('HEAD'))),
    );
    const excluded = await drain(
      port.graph.stream(info, { include: [rev('main')], exclude: [rev('feature')], order: 'date' }),
    );
    expect(excluded.flatMap((b) => b.subjects)).toEqual(['c']);
  });

  it('blobs and trees at revisions', async () => {
    const { port, info } = await make('basic');
    const readme = unwrapOk(await port.blob.read(info, rev('HEAD'), path('README.md'), {}));
    expect(text(readme.bytes)).toBe('hello world\n');
    expect(readme.info.isBinary).toBe(false);
    const old = unwrapOk(await port.blob.read(info, rev('HEAD~2'), path('README.md'), {}));
    expect(text(old.bytes)).toBe('hello\n');
    const root = unwrapOk(await port.blob.lsTree(info, rev('HEAD')));
    expect(root.map((e) => `${e.type} ${e.path}`)).toEqual([
      'blob README.md',
      'tree docs',
      'tree src',
    ]);
    expect(root[0]?.oid).toBe(readme.oid);
    expect(errCode(await port.blob.read(info, rev('HEAD~2'), path('docs/guide.md'), {}))).toBe(
      'NotFound',
    );
  });

  it('diffs of commits', async () => {
    const { port, info } = await make('basic');
    const c = unwrapOk(await port.log.revParse(info, rev('HEAD')));
    const b = unwrapOk(await port.log.revParse(info, rev('HEAD~1')));
    const summary = unwrapOk(await port.diff.summary(info, { kind: 'commit', oid: c }, {}));
    expect(summary.files.map((f) => [f.status, f.path, f.additions, f.deletions])).toEqual([
      ['A', 'docs/guide.md', 1, 0],
    ]);
    const file = unwrapOk(
      await port.diff.file(info, { kind: 'commit', oid: b }, path('README.md'), {}),
    );
    expect(file.hunks.flatMap((h) => h.lines.map((l) => `${l.kind}:${l.text}`))).toEqual([
      'del:hello',
      'add:hello world',
    ]);
    const range = unwrapOk(
      await port.diff.summary(info, { kind: 'range', from: rev('HEAD~2'), to: rev('HEAD') }, {}),
    );
    expect(range.files.map((f) => f.path)).toEqual(['README.md', 'docs/guide.md']);
  });

  it('file history and a clean status', async () => {
    const { port, info } = await make('basic');
    const history = await drain(port.history.history(info, path('README.md'), { follow: true }));
    expect(history.map((h) => [h.commit.subject, h.status])).toEqual([
      ['b', 'M'],
      ['a', 'A'],
    ]);
    const status = unwrapOk(await port.status.status(info, { untracked: 'all' }));
    expect(status.entries).toEqual([]);
    expect(status.head.ref).toBe('refs/heads/main');
  });

  it('an aborted signal is Cancelled', async () => {
    const { port, info } = await make('basic');
    const ac = new AbortController();
    ac.abort();
    expect(errCode(await port.refs.list(info, {}, { signal: ac.signal }))).toBe('Cancelled');
  });
});
