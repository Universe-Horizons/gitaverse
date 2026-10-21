import { describe, expect, it } from 'vitest';

import {
  oidFromBytes,
  unsafeOid,
  unsafeRefName,
  unsafeRepoId,
  unsafeRepoPath,
  unsafeRepoRelativePath,
  unsafeRevspec,
  type Oid,
  type RepositoryInfo,
} from '@git-averse/domain';
import type { ColumnarBatch, GraphQuery } from '@git-averse/ports';

import { drain, errCode, unwrapOk } from '../__fixtures__/helpers.js';
import { utf8 } from '../internal/bytes.js';

import { blobId } from './git-objects.js';
import { InMemoryReadModel, defaultCapabilities } from './in-memory-read-model.js';
import { scenarioBuilder, type ScenarioBuilder } from './scenario-builder.js';
import { blobKey, type ScenarioData } from './scenario-data.js';

const rev = unsafeRevspec;
const p = unsafeRepoRelativePath;

/** The `basic` fixture recipe plus a merge, a tag, a stash and a remote. */
function rich(): ScenarioBuilder {
  return scenarioBuilder()
    .commit('a', { files: { 'README.md': 'hello\n', 'src/index.ts': 'export {};\n' } })
    .commit('b', { files: { 'README.md': 'hello world\n' } })
    .commit('c', { files: { 'docs/guide.md': '# Guide\n' } })
    .branch('feature', { at: 'b', checkout: true })
    .commit('f1', {
      files: { 'src/feature.ts': 'export const f = 1;\n' },
      message: 'Add feature\n\nLonger body line.',
      author: { name: 'Bob', email: 'bob@example.com' },
    })
    .checkout('main')
    .merge('m', 'feature')
    .tag('v1.0.0', { at: 'b', message: 'release 1.0' })
    .tag('light', { at: 'a' })
    .remoteBranch('origin', 'main', { at: 'c' })
    .upstream('main', 'origin')
    .stash({ message: 'wip', files: { 'README.md': 'dirty\n' } })
    .config('user.name', 'Fixture User')
    .config('core.autocrlf', 'false', 'global');
}

function model(b: ScenarioBuilder = rich()): {
  readonly m: InMemoryReadModel;
  readonly info: RepositoryInfo;
  readonly data: ScenarioData;
  readonly b: ScenarioBuilder;
} {
  const data = b.build();
  return { m: new InMemoryReadModel(data), info: data.repo, data, b };
}

function batchOids(batch: ColumnarBatch): Oid[] {
  const out: Oid[] = [];
  for (let i = 0; i < batch.count; i++) {
    out.push(unwrapOk(oidFromBytes(batch.oids.subarray(i * batch.oidLen, (i + 1) * batch.oidLen))));
  }
  return out;
}

async function graphOids(
  m: InMemoryReadModel,
  info: RepositoryInfo,
  q: GraphQuery,
): Promise<Oid[]> {
  const batches = await drain(m.graph.stream(info, q));
  return batches.flatMap(batchOids);
}

describe('InMemoryReadModel: infrastructure', () => {
  it('uses git 2.43 capabilities by default, overridable', () => {
    const { data } = model();
    expect(new InMemoryReadModel(data).capabilities).toEqual(defaultCapabilities);
    const m = new InMemoryReadModel(data, { reftable: true, executable: 'C:\\git\\git.exe' });
    expect(m.capabilities.reftable).toBe(true);
    expect(m.capabilities.executable).toBe('C:\\git\\git.exe');
    expect(m.capabilities.version.minor).toBe(43);
  });

  it('copies the scenario: later changes to the input do not leak in', async () => {
    const { m, info, data } = model();
    data.refs.length = 0;
    expect(unwrapOk(await m.refs.list(info)).length).toBeGreaterThan(0);
    const copy = m.data;
    copy.commits.length = 0;
    expect(m.data.commits.length).toBeGreaterThan(0);
  });

  it('rejects a RepositoryInfo of another repository', async () => {
    const { m, info } = model();
    const other = { ...info, id: unsafeRepoId('other') };
    expect(errCode(await m.refs.list(other))).toBe('NotARepository');
    expect(errCode(await m.log.revParse(other, rev('HEAD')))).toBe('NotARepository');
  });

  it('every method honours an aborted signal (streams end with Cancelled)', async () => {
    const { m, info } = model();
    const ac = new AbortController();
    ac.abort();
    const o = { signal: ac.signal };
    expect(errCode(await m.discovery.head(info, o))).toBe('Cancelled');
    expect(errCode(await m.status.status(info, { untracked: 'all' }, o))).toBe('Cancelled');
    const s = m.log.search(info, {}, o);
    await drain(s).catch(() => undefined);
    expect(errCode(await s.completion)).toBe('Cancelled');
  });

  it('failNext queues failures per method; calls and callCount record usage', async () => {
    const { m, info } = model();
    m.failNext('refs.list', 'Io');
    m.failNext('refs.list', 'GitFailed');
    expect(errCode(await m.refs.list(info))).toBe('Io');
    expect(errCode(await m.refs.list(info))).toBe('GitFailed');
    expect((await m.refs.list(info)).ok).toBe(true);
    m.failNext('graph.stream', 'Timeout');
    const s = m.graph.stream(info, { include: [rev('HEAD')], exclude: [], order: 'topo' });
    expect(await drain(s)).toEqual([]);
    expect(errCode(await s.completion)).toBe('Timeout');
    expect(m.callCount('refs.list')).toBe(3);
    expect(m.callCount()).toBe(4);
    expect(m.calls.at(-1)).toBe('graph.stream');
  });

  it('mutate changes what later calls see', async () => {
    const { m, info, b } = model();
    const c = b.oid('c');
    m.mutate((d) => {
      const main = d.refs.find((r) => r.name === 'refs/heads/main');
      if (main !== undefined) Object.assign(main, { oid: c });
      d.status = {
        ...d.status,
        head: { kind: 'branch', ref: unsafeRefName('refs/heads/main'), oid: c },
      };
    });
    expect(unwrapOk(await m.log.revParse(info, rev('main')))).toBe(c);
    expect(unwrapOk(await m.log.revParse(info, rev('HEAD')))).toBe(c);
  });
});

describe('InMemoryReadModel: discovery', () => {
  it('discovers from the worktree, subdirectories and the git dir', async () => {
    const { m, info } = model();
    expect(unwrapOk(await m.discovery.discover('/repo'))).toEqual(info);
    expect(unwrapOk(await m.discovery.discover('/repo/src/deep/'))).toEqual(info);
    expect(unwrapOk(await m.discovery.discover('/repo/.git'))).toEqual(info);
    expect(errCode(await m.discovery.discover('/repository-other'))).toBe('NotARepository');
    expect(errCode(await m.discovery.discover('/'))).toBe('NotARepository');
  });

  it('discovers Windows paths with either separator', async () => {
    const data = scenarioBuilder({ path: 'C:\\Users\\dev\\My Repo' }).build();
    data.repo = { ...data.repo, gitDir: data.repo.worktree ?? data.repo.gitDir };
    const m = new InMemoryReadModel(data);
    expect((await m.discovery.discover('C:\\Users\\dev\\My Repo\\src')).ok).toBe(true);
    expect((await m.discovery.discover('C:\\Users\\dev\\My Repo/src')).ok).toBe(true);
    expect(errCode(await m.discovery.discover('C:\\Users\\dev\\My Repo2'))).toBe('NotARepository');
  });

  it('reports HEAD and the operation state; init is Unsupported', async () => {
    const { m, info, b } = model();
    expect(unwrapOk(await m.discovery.head(info))).toEqual({
      kind: 'branch',
      ref: 'refs/heads/main',
      oid: b.oid('m'),
    });
    expect(unwrapOk(await m.discovery.operationState(info))).toEqual({ kind: 'none' });
    expect(errCode(await m.discovery.init('/x', {}))).toBe('Unsupported');
  });

  it('reports an operation in progress', async () => {
    const data = scenarioBuilder()
      .commit('a')
      .operation({ kind: 'merge', heads: [unsafeOid('f'.repeat(40))] })
      .build();
    const m = new InMemoryReadModel(data);
    expect(unwrapOk(await m.discovery.operationState(data.repo)).kind).toBe('merge');
  });
});

describe('InMemoryReadModel: log', () => {
  it('reads commits by oid, in the requested order, NotFound for unknown ids', async () => {
    const { m, info, b } = model();
    const c = unwrapOk(await m.log.commit(info, b.oid('f1')));
    expect(c.subject).toBe('Add feature');
    expect(c.body).toBe('Longer body line.');
    expect(c.author.name).toBe('Bob');
    expect(c.parents).toEqual([b.oid('b')]);
    const list = unwrapOk(await m.log.commits(info, [b.oid('c'), b.oid('a')]));
    expect(list.map((x) => x.subject)).toEqual(['c', 'a']);
    const missing = unsafeOid('0'.repeat(40));
    expect(errCode(await m.log.commit(info, missing))).toBe('NotFound');
    expect(errCode(await m.log.commits(info, [b.oid('a'), missing]))).toBe('NotFound');
  });

  it('revParse handles HEAD, @, refs, short names, peeled tags, ancestry and abbreviations', async () => {
    const { m, info, b } = model();
    const cases: [string, string][] = [
      ['HEAD', 'm'],
      ['@', 'm'],
      ['main', 'm'],
      ['refs/heads/feature', 'f1'],
      ['heads/feature', 'f1'],
      ['origin/main', 'c'],
      ['v1.0.0', 'b'],
      ['v1.0.0^{}', 'b'],
      ['v1.0.0^{commit}', 'b'],
      ['light', 'a'],
      ['HEAD~1', 'c'],
      ['HEAD^2', 'f1'],
      ['HEAD^2~1', 'b'],
      ['HEAD~~', 'b'],
      ['HEAD^^^', 'a'],
      ['HEAD^0', 'm'],
      [b.oid('c'), 'c'],
      [b.oid('c').slice(0, 7), 'c'],
      [b.oid('c').slice(0, 7).toUpperCase(), 'c'],
    ];
    for (const [r, label] of cases) {
      expect(unwrapOk(await m.log.revParse(info, rev(r))), r).toBe(b.oid(label));
    }
    expect(unwrapOk(await m.log.revParse(info, rev('stash@{0}')))).toBe(m.data.stashes[0]?.oid);
    expect(unwrapOk(await m.log.revParse(info, rev('stash')))).toBe(m.data.stashes[0]?.oid);
  });

  it('revParse fails with UnknownRevision', async () => {
    const { m, info } = model();
    for (const r of [
      'nope',
      'HEAD~10',
      'HEAD^3',
      'main..feature',
      'HEAD:README.md',
      'stash@{5}',
      'v1.0.0^{tree}',
      'abc',
    ]) {
      expect(errCode(await m.log.revParse(info, rev(r))), r).toBe('UnknownRevision');
    }
  });

  it('revParse reports an ambiguous abbreviation', async () => {
    const data = scenarioBuilder().commit('a').build();
    const one = data.commits[0];
    if (one === undefined) throw new Error('no commit');
    const twin = { ...one, oid: unsafeOid(`${one.oid.slice(0, 6)}${'0'.repeat(34)}`) };
    data.commits.push(twin);
    const m = new InMemoryReadModel(data);
    const r = await m.log.revParse(data.repo, rev(one.oid.slice(0, 6)));
    expect(errCode(r)).toBe('UnknownRevision');
    expect(r.ok ? undefined : r.error.message.key).toBe('testing.revision.ambiguous');
  });

  it('revParse of HEAD in an unborn repository is UnknownRevision', async () => {
    const data = scenarioBuilder().build();
    const m = new InMemoryReadModel(data);
    expect(errCode(await m.log.revParse(data.repo, rev('HEAD')))).toBe('UnknownRevision');
  });

  it('revParse prefers a ref spelled like a hex prefix over the abbreviation, as git does', async () => {
    const b = scenarioBuilder().commit('a').commit('b');
    // A branch named after the first 7 hex digits of commit b, pointing at a.
    const spelledLikeB = b.oid('b').slice(0, 7);
    const data = b.branch(spelledLikeB, { at: 'a' }).build();
    const m = new InMemoryReadModel(data);
    expect(unwrapOk(await m.log.revParse(data.repo, rev(spelledLikeB)))).toBe(b.oid('a'));
    expect(unwrapOk(await m.log.revParse(data.repo, rev(b.oid('b').slice(0, 8))))).toBe(b.oid('b'));
    expect(unwrapOk(await m.log.revParse(data.repo, rev(b.oid('b'))))).toBe(b.oid('b'));
  });

  it('revParse resolves the full ids of stash commits', async () => {
    const b = scenarioBuilder()
      .commit('a')
      .stash({ files: { 'x.txt': 'x\n' } });
    const data = b.build();
    const m = new InMemoryReadModel(data);
    const stash = data.stashes[0];
    if (stash === undefined) throw new Error('no stash');
    expect(unwrapOk(await m.log.revParse(data.repo, rev(stash.oid)))).toBe(stash.oid);
    expect(unwrapOk(await m.log.revParse(data.repo, rev(`${stash.indexOid}^`)))).toBe(b.oid('a'));
  });

  it('mergeBase and isAncestor', async () => {
    const { m, info, b } = model();
    expect(unwrapOk(await m.log.mergeBase(info, rev(b.oid('c')), rev('feature')))).toBe(b.oid('b'));
    expect(unwrapOk(await m.log.isAncestor(info, rev(b.oid('a')), rev('HEAD')))).toBe(true);
    expect(unwrapOk(await m.log.isAncestor(info, rev('HEAD'), rev('HEAD')))).toBe(true);
    expect(unwrapOk(await m.log.isAncestor(info, rev('feature'), rev(b.oid('c'))))).toBe(false);
    expect(errCode(await m.log.mergeBase(info, rev('nope'), rev('HEAD')))).toBe('UnknownRevision');
    expect(errCode(await m.log.mergeBase(info, rev('HEAD'), rev('nope')))).toBe('UnknownRevision');
    expect(errCode(await m.log.isAncestor(info, rev('nope'), rev('HEAD')))).toBe('UnknownRevision');
    expect(errCode(await m.log.isAncestor(info, rev('HEAD'), rev('nope')))).toBe('UnknownRevision');
  });

  it('mergeBase of unrelated histories is null', async () => {
    const b = scenarioBuilder()
      .commit('a')
      .commit('orphan', { parents: [] })
      .branch('lonely', { at: 'orphan' });
    const data = b.build();
    const m = new InMemoryReadModel(data);
    expect(unwrapOk(await m.log.mergeBase(data.repo, rev(b.oid('a')), rev('lonely')))).toBeNull();
  });

  it('containingRefs lists branches, remote branches and tags containing a commit', async () => {
    const { m, info, b } = model();
    expect(unwrapOk(await m.log.containingRefs(info, b.oid('b'), 'branch'))).toEqual([
      'refs/heads/feature',
      'refs/heads/main',
    ]);
    expect(unwrapOk(await m.log.containingRefs(info, b.oid('f1'), 'branch'))).toEqual([
      'refs/heads/feature',
      'refs/heads/main',
    ]);
    expect(unwrapOk(await m.log.containingRefs(info, b.oid('c'), 'branch'))).toEqual([
      'refs/heads/main',
    ]);
    expect(unwrapOk(await m.log.containingRefs(info, b.oid('c'), 'remote'))).toEqual([
      'refs/remotes/origin/main',
    ]);
    expect(unwrapOk(await m.log.containingRefs(info, b.oid('a'), 'tag'))).toEqual([
      'refs/tags/light',
      'refs/tags/v1.0.0',
    ]);
  });

  describe('search', () => {
    it('walks HEAD newest first by default', async () => {
      const { m, info } = model();
      const all = await drain(m.log.search(info, {}));
      expect(all.map((c) => c.subject)).toEqual(["Merge 'feature'", 'Add feature', 'c', 'b', 'a']);
      expect(all[0]?.parents).toHaveLength(2);
    });

    it('filters by message text (fixed string or regex) and by author/committer', async () => {
      const { m, info } = model();
      const subjects = async (q: Parameters<typeof m.log.search>[1]): Promise<string[]> =>
        (await drain(m.log.search(info, q))).map((c) => c.subject);
      expect(await subjects({ text: 'Longer body' })).toEqual(['Add feature']);
      expect(await subjects({ text: '^[ab]$', grepRegex: true })).toEqual(['b', 'a']);
      expect(await subjects({ text: '^[ab]$' })).toEqual([]);
      expect(await subjects({ authors: ['^Bob'] })).toEqual(['Add feature']);
      expect(await subjects({ authors: ['bob@', '(unclosed'] })).toEqual(['Add feature']);
      expect(await subjects({ text: 'Bob', textIn: ['author'] })).toEqual(['Add feature']);
      expect(await subjects({ text: 'Bob', textIn: ['committer'] })).toEqual([]);
    });

    it('rejects an invalid regex with InvalidArgument', async () => {
      const { m, info } = model();
      const s = m.log.search(info, { text: '(', grepRegex: true });
      expect(await drain(s)).toEqual([]);
      expect(errCode(await s.completion)).toBe('InvalidArgument');
      const s2 = m.log.search(info, { pickaxe: { text: '[', regex: true } });
      await drain(s2);
      expect(errCode(await s2.completion)).toBe('InvalidArgument');
    });

    it('filters by paths, dates, sha prefix, with limit and skip', async () => {
      const { m, info, b } = model();
      const subjects = async (q: Parameters<typeof m.log.search>[1]): Promise<string[]> =>
        (await drain(m.log.search(info, q))).map((c) => c.subject);
      expect(await subjects({ paths: [{ path: 'README.md' }] })).toEqual(['b', 'a']);
      expect(await subjects({ paths: [{ path: 'src' }] })).toEqual(['Add feature', 'a']);
      expect(await subjects({ paths: [{ path: 'src/*.ts', magic: 'glob' }] })).toEqual([
        'Add feature',
        'a',
      ]);
      const tb = unwrapOk(await m.log.commit(info, b.oid('b'))).committer.time;
      expect(await subjects({ since: tb, until: tb })).toEqual(['b']);
      expect(await subjects({ shaPrefix: b.oid('c').slice(0, 8).toUpperCase() })).toEqual(['c']);
      expect(await subjects({ limit: 2 })).toEqual(["Merge 'feature'", 'Add feature']);
      expect(await subjects({ skip: 3, limit: 1 })).toEqual(['b']);
    });

    it('searches from given refs or all refs', async () => {
      const { m, info } = model();
      const subjects = async (q: Parameters<typeof m.log.search>[1]): Promise<string[]> =>
        (await drain(m.log.search(info, q))).map((c) => c.subject);
      expect(await subjects({ refs: [rev('feature')] })).toEqual(['Add feature', 'b', 'a']);
      expect((await subjects({ refs: 'all' })).length).toBeGreaterThanOrEqual(5);
      const s = m.log.search(info, { refs: [rev('nope')] });
      await drain(s);
      expect(errCode(await s.completion)).toBe('UnknownRevision');
    });

    it('pickaxe -S counts occurrences; -G matches changed lines', async () => {
      const { m, info } = model();
      const subjects = async (q: Parameters<typeof m.log.search>[1]): Promise<string[]> =>
        (await drain(m.log.search(info, q))).map((c) => c.subject);
      expect(await subjects({ pickaxe: { text: 'world' } })).toEqual(['b']);
      expect(await subjects({ pickaxe: { text: 'hello' } })).toEqual(['a']);
      expect(await subjects({ pickaxe: { text: '^hello', regex: true } })).toEqual(['b', 'a']);
      expect(await subjects({ pickaxe: { text: '' } })).toEqual([]);
    });

    it('stops pushing when cancelled mid-stream', async () => {
      const { m, info } = model();
      const ac = new AbortController();
      const s = m.log.search(info, {}, { signal: ac.signal });
      const seen: string[] = [];
      for await (const c of s) {
        seen.push(c.subject);
        ac.abort();
      }
      expect(seen.length).toBeLessThan(5);
      expect(errCode(await s.completion)).toBe('Cancelled');
    });
  });
});

describe('InMemoryReadModel: graph', () => {
  it('streams columnar batches with parents, times, authors and merge flags', async () => {
    const { m, info, b } = model();
    const batches = await drain(
      m.graph.stream(info, { include: [rev('HEAD')], exclude: [], order: 'date' }),
    );
    expect(batches).toHaveLength(1);
    const batch = batches[0];
    if (batch === undefined) throw new Error('no batch');
    expect(batch.count).toBe(5);
    expect(batch.oidLen).toBe(20);
    expect(batchOids(batch)).toEqual(['m', 'f1', 'c', 'b', 'a'].map((l) => b.oid(l)));
    expect(Array.from(batch.parentOffsets)).toEqual([0, 2, 3, 4, 5, 5]);
    expect(unwrapOk(oidFromBytes(batch.parentOids.subarray(0, 20)))).toBe(b.oid('c'));
    expect(unwrapOk(oidFromBytes(batch.parentOids.subarray(20, 40)))).toBe(b.oid('f1'));
    expect(Array.from(batch.isMerge)).toEqual([1, 0, 0, 0, 0]);
    expect(batch.subjects).toEqual(["Merge 'feature'", 'Add feature', 'c', 'b', 'a']);
    expect(batch.authorNames[1]).toBe('Bob');
    expect(batch.authorEmails[1]).toBe('bob@example.com');
    expect(batch.authorTimes[0]).toBeGreaterThan(batch.authorTimes[4] ?? Infinity);
  });

  it('topo order keeps each line of history together; children before parents', async () => {
    const b = scenarioBuilder()
      .commit('base')
      .branch('side', { checkout: true })
      .commit('s1')
      .checkout('main')
      .commit('m1')
      .checkout('side')
      .commit('s2')
      .checkout('main')
      .commit('m2')
      .merge('merge', 'side');
    const data = b.build();
    const m = new InMemoryReadModel(data);
    const topo = await graphOids(m, data.repo, {
      include: [rev('HEAD')],
      exclude: [],
      order: 'topo',
    });
    const date = await graphOids(m, data.repo, {
      include: [rev('HEAD')],
      exclude: [],
      order: 'date',
    });
    const name = (o: Oid): string =>
      ['base', 's1', 'm1', 's2', 'm2', 'merge'].find((l) => b.oid(l) === o) ?? '?';
    expect(date.map(name)).toEqual(['merge', 'm2', 's2', 'm1', 's1', 'base']);
    expect(topo.map(name)).toEqual(['merge', 'm2', 'm1', 's2', 's1', 'base']);
  });

  it('honours exclude, firstParent, limit, skip, authors, paths and dates', async () => {
    const { m, info, b } = model();
    const q = (extra: Partial<GraphQuery>): GraphQuery => ({
      include: [rev('HEAD')],
      exclude: [],
      order: 'date',
      ...extra,
    });
    const names = async (extra: Partial<GraphQuery>): Promise<string[]> =>
      (await graphOids(m, info, q(extra))).map(
        (o) => ['m', 'f1', 'c', 'b', 'a'].find((l) => b.oid(l) === o) ?? '?',
      );
    expect(await names({ exclude: [rev('feature')] })).toEqual(['m', 'c']);
    expect(await names({ firstParent: true })).toEqual(['m', 'c', 'b', 'a']);
    expect(await names({ limit: 2, skip: 1 })).toEqual(['f1', 'c']);
    expect(await names({ authors: ['Bob'] })).toEqual(['f1']);
    expect(await names({ paths: [{ path: 'docs' }] })).toEqual(['c']);
    expect(await names({ paths: [{ path: 'README.md', magic: 'exclude' }], limit: 3 })).toEqual([
      'm',
      'f1',
      'c',
    ]);
    const tc = unwrapOk(await m.log.commit(info, b.oid('c'))).committer.time;
    expect(await names({ since: tc })).toEqual(['m', 'f1', 'c']);
    expect(await names({ until: tc - 1 })).toEqual(['b', 'a']);
    expect(await names({ include: [] })).toEqual([]);
  });

  it('firstParent batches carry only first parents but keep the merge flag', async () => {
    const { m, info } = model();
    const [batch] = await drain(
      m.graph.stream(info, {
        include: [rev('HEAD')],
        exclude: [],
        order: 'topo',
        firstParent: true,
      }),
    );
    expect(batch?.parentOffsets[1]).toBe(1);
    expect(batch?.isMerge[0]).toBe(1);
  });

  it('splits into batches of batchSize and stops on cancellation mid-stream', async () => {
    let b = scenarioBuilder();
    for (let i = 0; i < 25; i++) b = b.commit(`c${String(i)}`);
    const data = b.build();
    const m = new InMemoryReadModel(data, {}, { batchSize: 10 });
    const q: GraphQuery = { include: [rev('HEAD')], exclude: [], order: 'topo' };
    const sizes = (await drain(m.graph.stream(data.repo, q))).map((x) => x.count);
    expect(sizes).toEqual([10, 10, 5]);
    const ac = new AbortController();
    const s = m.graph.stream(data.repo, q, { signal: ac.signal });
    let seen = 0;
    for await (const batch of s) {
      seen += batch.count;
      ac.abort();
    }
    expect(seen).toBe(10);
    expect(errCode(await s.completion)).toBe('Cancelled');
  });

  it('unknown tips end the stream with UnknownRevision', async () => {
    const { m, info } = model();
    for (const q of [
      { include: [rev('nope')], exclude: [], order: 'topo' as const },
      { include: [rev('HEAD')], exclude: [rev('nope')], order: 'topo' as const },
    ]) {
      const s = m.graph.stream(info, q);
      expect(await drain(s)).toEqual([]);
      expect(errCode(await s.completion)).toBe('UnknownRevision');
    }
  });

  it('sha256 repositories use 32-byte oids', async () => {
    const b = scenarioBuilder({ objectFormat: 'sha256' }).commit('a').commit('b');
    const data = b.build();
    expect(b.oid('a')).toHaveLength(64);
    const m = new InMemoryReadModel(data);
    const [batch] = await drain(
      m.graph.stream(data.repo, { include: [rev('HEAD')], exclude: [], order: 'topo' }),
    );
    expect(batch?.oidLen).toBe(32);
    expect(batch === undefined ? [] : batchOids(batch)).toEqual([b.oid('b'), b.oid('a')]);
  });
});

describe('InMemoryReadModel: refs', () => {
  it('lists refs sorted by name without the enrich-only fields', async () => {
    const { m, info } = model();
    const refs = unwrapOk(await m.refs.list(info));
    expect(refs.map((r) => r.name)).toEqual([
      'refs/heads/feature',
      'refs/heads/main',
      'refs/remotes/origin/main',
      'refs/stash',
      'refs/tags/light',
      'refs/tags/v1.0.0',
    ]);
    expect(refs.every((r) => r.annotation === undefined && r.aheadBehindHead === undefined)).toBe(
      true,
    );
    const main = refs.find((r) => r.name === 'refs/heads/main');
    expect(main?.isHead).toBe(true);
    expect(main?.upstream).toBe('refs/remotes/origin/main');
    expect(main?.track).toEqual({ ahead: 2, behind: 0 });
    const tag = refs.find((r) => r.name === 'refs/tags/v1.0.0');
    expect(tag?.objectType).toBe('tag');
    expect(tag?.peeled).toBeDefined();
  });

  it('filters by for-each-ref patterns and rejects unsafe patterns', async () => {
    const { m, info } = model();
    const names = async (patterns: string[]): Promise<string[]> =>
      unwrapOk(await m.refs.list(info, { patterns })).map((r) => r.name);
    expect(await names(['refs/heads/'])).toEqual(['refs/heads/feature', 'refs/heads/main']);
    expect(await names(['refs/heads'])).toEqual(['refs/heads/feature', 'refs/heads/main']);
    expect(await names(['refs/tags/v*'])).toEqual(['refs/tags/v1.0.0']);
    expect(await names(['refs/heads/ma?n', 'refs/stash'])).toEqual([
      'refs/heads/main',
      'refs/stash',
    ]);
    expect(await names(['refs/he'])).toEqual([]);
    expect(errCode(await m.refs.list(info, { patterns: ['--all'] }))).toBe('InvalidArgument');
    expect(errCode(await m.refs.list(info, { patterns: ['refs/\nx'] }))).toBe('InvalidArgument');
  });

  it('never returns internal refs', async () => {
    const { m, info, b } = model();
    m.mutate((d) => {
      d.refs.push({
        name: unsafeRefName('refs/git-averse/undo/1'),
        oid: b.oid('a'),
        objectType: 'commit',
        isHead: false,
      });
    });
    expect(
      unwrapOk(await m.refs.list(info)).some((r) => r.name.startsWith('refs/git-averse/')),
    ).toBe(false);
    expect(
      unwrapOk(
        await m.refs.enrich(info, [unsafeRefName('refs/git-averse/undo/1')], ['annotation']),
      ),
    ).toEqual([]);
  });

  it('enrich fills annotation and ahead/behind HEAD, in input order, skipping missing refs', async () => {
    const { m, info } = model();
    const out = unwrapOk(
      await m.refs.enrich(
        info,
        [
          unsafeRefName('refs/tags/v1.0.0'),
          unsafeRefName('refs/heads/gone'),
          unsafeRefName('refs/heads/feature'),
          unsafeRefName('refs/tags/light'),
        ],
        ['annotation', 'aheadBehindHead'],
      ),
    );
    expect(out.map((r) => r.name)).toEqual([
      'refs/tags/v1.0.0',
      'refs/heads/feature',
      'refs/tags/light',
    ]);
    expect(out[0]?.annotation?.subject).toBe('release 1.0');
    expect(out[0]?.aheadBehindHead).toEqual({ ahead: 0, behind: 3 });
    expect(out[1]?.aheadBehindHead).toEqual({ ahead: 0, behind: 2 });
    expect(out[2]?.annotation).toBeUndefined();
    const onlyAnnotation = unwrapOk(
      await m.refs.enrich(info, [unsafeRefName('refs/tags/v1.0.0')], ['annotation']),
    );
    expect(onlyAnnotation[0]?.aheadBehindHead).toBeUndefined();
  });

  it('lists stashes stash@{0} first', async () => {
    const b = rich().stash({ message: 'second', files: { 'x.txt': 'x\n' } });
    const { m, info } = model(b);
    const stashes = unwrapOk(await m.refs.stashes(info));
    expect(stashes.map((s) => [s.index, s.message])).toEqual([
      [0, 'On main: second'],
      [1, 'On main: wip'],
    ]);
  });
});

describe('InMemoryReadModel: status', () => {
  it('derives status entries from HEAD, index and worktree contents', async () => {
    const b = rich()
      .index({ 'staged.txt': 'new\n', 'README.md': 'staged\n' })
      .worktree({ 'README.md': 'worktree\n', 'untracked.txt': 'u\n', 'src/index.ts': null });
    const { m, info } = model(b);
    const s = unwrapOk(await m.status.status(info, { untracked: 'all' }));
    expect(s.entries.map((e) => `${e.index}${e.worktree} ${e.path}`)).toEqual([
      'MM README.md',
      '.D src/index.ts',
      'A. staged.txt',
      '?? untracked.txt',
    ]);
    expect(s.untrackedMode).toBe('all');
    expect(s.head.kind).toBe('branch');
    expect(s.upstream).toEqual({ ref: 'refs/remotes/origin/main', ahead: 2, behind: 0 });
    expect(s.stashCount).toBe(1);
  });

  it('filters untracked, ignored and paths', async () => {
    const b = scenarioBuilder()
      .commit('a', { files: { 'a.txt': '1\n', 'dir/b.txt': '2\n' } })
      .statusEntries([
        {
          path: p('a.txt'),
          index: 'M',
          worktree: '.',
          modes: { head: '100644', index: '100644', worktree: '100644' },
          pathLossy: false,
        },
        {
          path: p('dir/b.txt'),
          index: '.',
          worktree: 'M',
          modes: { head: '100644', index: '100644', worktree: '100644' },
          pathLossy: false,
        },
        {
          path: p('new file.txt'),
          index: '?',
          worktree: '?',
          modes: { head: '000000', index: '000000', worktree: '000000' },
          pathLossy: false,
        },
        {
          path: p('build/out.o'),
          index: '!',
          worktree: '!',
          modes: { head: '000000', index: '000000', worktree: '000000' },
          pathLossy: false,
        },
      ]);
    const { m, info } = model(b);
    const paths = async (o: Parameters<typeof m.status.status>[1]): Promise<string[]> =>
      unwrapOk(await m.status.status(info, o)).entries.map((e) => e.path);
    expect(await paths({ untracked: 'all' })).toEqual(['a.txt', 'dir/b.txt', 'new file.txt']);
    expect(await paths({ untracked: 'no' })).toEqual(['a.txt', 'dir/b.txt']);
    expect(await paths({ untracked: 'normal', ignored: true })).toEqual([
      'a.txt',
      'dir/b.txt',
      'new file.txt',
      'build/out.o',
    ]);
    expect(await paths({ untracked: 'all', paths: [{ path: 'dir' }] })).toEqual(['dir/b.txt']);
    expect(
      await paths({ untracked: 'all', paths: [{ path: 'NEW FILE.TXT', magic: 'icase' }] }),
    ).toEqual(['new file.txt']);
  });

  it('a bare repository has no status', async () => {
    const data = scenarioBuilder({ bare: true, path: '/srv/repo.git' }).commit('a').build();
    expect(data.repo.worktree).toBeNull();
    expect(data.repo.gitDir).toBe('/srv/repo.git');
    const m = new InMemoryReadModel(data);
    expect(errCode(await m.status.status(data.repo, { untracked: 'all' }))).toBe('Unsupported');
  });
});

describe('InMemoryReadModel: diff', () => {
  it('commit diffs against the first parent, with numstat and hunks', async () => {
    const { m, info, b } = model();
    const d = unwrapOk(await m.diff.summary(info, { kind: 'commit', oid: b.oid('b') }, {}));
    expect(d).toEqual({
      files: [
        {
          path: 'README.md',
          status: 'M',
          binary: false,
          additions: 1,
          deletions: 1,
          modeOld: '100644',
          modeNew: '100644',
        },
      ],
      truncated: false,
    });
    const f = unwrapOk(
      await m.diff.file(info, { kind: 'commit', oid: b.oid('b') }, p('README.md'), {}),
    );
    expect(f.hunks).toEqual([
      {
        header: { oldStart: 1, oldLines: 1, newStart: 1, newLines: 1 },
        lines: [
          { kind: 'del', text: 'hello', oldNo: 1 },
          { kind: 'add', text: 'hello world', newNo: 1 },
        ],
      },
    ]);
    expect(f.eol).toBe('lf');
    expect(f.noNewlineAtEof).toEqual({ old: false, new: false });
  });

  it('a root commit adds every file', async () => {
    const { m, info, b } = model();
    const d = unwrapOk(await m.diff.summary(info, { kind: 'commit', oid: b.oid('a') }, {}));
    expect(d.files.map((f) => `${f.status} ${f.path}`)).toEqual(['A README.md', 'A src/index.ts']);
  });

  it('merges: first parent, a given parent, or all parents', async () => {
    const { m, info, b } = model();
    const files = async (parent?: Oid | 'first' | 'all'): Promise<string[]> =>
      unwrapOk(
        await m.diff.summary(
          info,
          { kind: 'commit', oid: b.oid('m'), ...(parent === undefined ? {} : { parent }) },
          {},
        ),
      ).files.map((f) => f.path);
    expect(await files()).toEqual(['src/feature.ts']);
    expect(await files('first')).toEqual(['src/feature.ts']);
    expect(await files(b.oid('f1'))).toEqual(['docs/guide.md']);
    expect(await files('all')).toEqual([]);
    expect(
      errCode(
        await m.diff.summary(info, { kind: 'commit', oid: b.oid('m'), parent: b.oid('a') }, {}),
      ),
    ).toBe('InvalidArgument');
    expect(
      errCode(await m.diff.summary(info, { kind: 'commit', oid: unsafeOid('0'.repeat(40)) }, {})),
    ).toBe('UnknownRevision');
  });

  it('range, stash and commitVsWorktree diffs', async () => {
    const b = rich().worktree({ 'README.md': 'edited\n' });
    const { m, info } = model(b);
    const range = unwrapOk(
      await m.diff.summary(info, { kind: 'range', from: rev('light'), to: rev('HEAD') }, {}),
    );
    expect(range.files.map((f) => `${f.status} ${f.path}`)).toEqual([
      'M README.md',
      'A docs/guide.md',
      'A src/feature.ts',
    ]);
    const stash = unwrapOk(await m.diff.summary(info, { kind: 'stash', index: 0 }, {}));
    expect(stash.files.map((f) => f.path)).toEqual(['README.md']);
    expect(errCode(await m.diff.summary(info, { kind: 'stash', index: 3 }, {}))).toBe(
      'UnknownRevision',
    );
    const vsWt = unwrapOk(
      await m.diff.summary(info, { kind: 'commitVsWorktree', oid: b.oid('a') }, {}),
    );
    expect(vsWt.files.map((f) => f.path)).toEqual(['README.md', 'docs/guide.md', 'src/feature.ts']);
    expect(
      errCode(
        await m.diff.summary(
          info,
          { kind: 'commitVsWorktree', oid: unsafeOid('0'.repeat(40)) },
          {},
        ),
      ),
    ).toBe('UnknownRevision');
    expect(
      errCode(await m.diff.summary(info, { kind: 'range', from: rev('x'), to: rev('HEAD') }, {})),
    ).toBe('UnknownRevision');
    expect(
      errCode(await m.diff.summary(info, { kind: 'range', from: rev('HEAD'), to: rev('x') }, {})),
    ).toBe('UnknownRevision');
  });

  it('worktree, index and head diffs from file contents', async () => {
    const b = scenarioBuilder()
      .commit('a', { files: { 'a.txt': 'one\n', 'b.txt': 'two\n' } })
      .index({ 'a.txt': 'one staged\n' })
      .worktree({ 'b.txt': 'two edited\n' });
    const { m, info } = model(b);
    const paths = async (kind: 'worktree' | 'index' | 'head'): Promise<string[]> =>
      unwrapOk(await m.diff.summary(info, { kind }, {})).files.map((f) => f.path);
    expect(await paths('index')).toEqual(['a.txt']);
    expect(await paths('worktree')).toEqual(['b.txt']);
    expect(await paths('head')).toEqual(['a.txt', 'b.txt']);
  });

  it('without file contents, worktree/index diffs come from status entries', async () => {
    const b = scenarioBuilder()
      .commit('a', { files: { 'a.txt': '1\n' } })
      .statusEntries([
        {
          path: p('z.txt'),
          index: 'M',
          worktree: '.',
          modes: { head: '100644', index: '100644', worktree: '100644' },
          pathLossy: false,
        },
        {
          path: p('y.txt'),
          index: '.',
          worktree: 'D',
          modes: { head: '100644', index: '100644', worktree: '000000' },
          pathLossy: false,
        },
        {
          path: p('new.txt'),
          origPath: p('old.txt'),
          index: 'R',
          worktree: '.',
          modes: { head: '100644', index: '100644', worktree: '100644' },
          pathLossy: false,
        },
        {
          path: p('u.txt'),
          index: '?',
          worktree: '?',
          modes: { head: '000000', index: '000000', worktree: '000000' },
          pathLossy: false,
        },
      ]);
    const { m, info } = model(b);
    const summary = async (kind: 'worktree' | 'index' | 'head'): Promise<string[]> =>
      unwrapOk(await m.diff.summary(info, { kind }, {})).files.map(
        (f) => `${f.status} ${f.path}${f.origPath === undefined ? '' : ` <- ${f.origPath}`}`,
      );
    expect(await summary('index')).toEqual(['R new.txt <- old.txt', 'M z.txt']);
    expect(await summary('worktree')).toEqual(['D y.txt']);
    expect(await summary('head')).toEqual(['R new.txt <- old.txt', 'D y.txt', 'M z.txt']);
  });

  it('detects exact renames (and not with renames: false), type changes and modes', async () => {
    const data = scenarioBuilder()
      .commit('a', { files: { 'old name.txt': 'same\n', link: 'target' } })
      .commit('b', { files: { 'old name.txt': null, 'new name.txt': 'same\n' } })
      .build();
    data.modes = { [blobKey(data.commits[0]?.oid ?? '', 'link')]: '120000' };
    const m = new InMemoryReadModel(data);
    const b2 = data.commits[1]?.oid ?? unsafeOid('0'.repeat(40));
    const renamed = unwrapOk(await m.diff.summary(data.repo, { kind: 'commit', oid: b2 }, {}));
    expect(renamed.files.map((f) => [f.status, f.path, f.origPath, f.similarity])).toEqual(
      [
        ['R', 'new name.txt', 'old name.txt', 100],
        ['T', 'link', undefined, undefined],
      ].sort((x, y) => String(x[1]).localeCompare(String(y[1]))),
    );
    const plain = unwrapOk(
      await m.diff.summary(data.repo, { kind: 'commit', oid: b2 }, { renames: false }),
    );
    expect(plain.files.map((f) => `${f.status} ${f.path}`)).toEqual([
      'T link',
      'A new name.txt',
      'D old name.txt',
    ]);
  });

  it('binary files have no hunks and no line counts', async () => {
    const b = scenarioBuilder()
      .commit('a', { files: { 'img.png': new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0, 1, 2]) } })
      .commit('b', { files: { 'img.png': new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0, 9, 9]) } });
    const { m, info } = model(b);
    const f = unwrapOk(
      await m.diff.file(info, { kind: 'commit', oid: b.oid('b') }, p('img.png'), {}),
    );
    expect(f.binary).toBe(true);
    expect(f.hunks).toEqual([]);
    expect(f.additions).toBeUndefined();
  });

  it('context, whitespace options, CRLF, missing final newline and maxBytes truncation', async () => {
    const before = Array.from({ length: 30 }, (_, i) => `line ${String(i)}`).join('\n') + '\n';
    const after = before.replace('line 2\n', 'line 2 changed\n').replace('line 25\n', 'line  25\n');
    const b = scenarioBuilder()
      .commit('a', { files: { 'f.txt': before, 'crlf.txt': 'a\r\nb\r\n', 'eof.txt': 'x\ny' } })
      .commit('b', { files: { 'f.txt': after, 'crlf.txt': 'a\r\nc\r\n', 'eof.txt': 'x\nz' } });
    const { m, info } = model(b);
    const spec = { kind: 'commit' as const, oid: b.oid('b') };
    const f = unwrapOk(await m.diff.file(info, spec, p('f.txt'), {}));
    expect(f.hunks).toHaveLength(2);
    expect(f.hunks[0]?.header).toEqual({ oldStart: 1, oldLines: 6, newStart: 1, newLines: 6 });
    const ctx0 = unwrapOk(await m.diff.file(info, spec, p('f.txt'), { context: 0 }));
    expect(ctx0.hunks[0]?.header).toEqual({ oldStart: 3, oldLines: 1, newStart: 3, newLines: 1 });
    const ws = unwrapOk(await m.diff.file(info, spec, p('f.txt'), { ignoreWhitespace: 'change' }));
    expect(ws.hunks).toHaveLength(1);
    const wsAll = unwrapOk(await m.diff.summary(info, spec, { ignoreWhitespace: 'all' }));
    expect(wsAll.files.find((x) => x.path === 'f.txt')?.additions).toBe(1);
    const eolOpt = unwrapOk(await m.diff.summary(info, spec, { ignoreWhitespace: 'eol' }));
    expect(eolOpt.files.find((x) => x.path === 'f.txt')?.additions).toBe(2);
    const crlf = unwrapOk(await m.diff.file(info, spec, p('crlf.txt'), {}));
    expect(crlf.eol).toBe('crlf');
    expect(crlf.hunks[0]?.lines.map((l) => l.text)).toEqual(['a\r', 'b\r', 'c\r']);
    const eof = unwrapOk(await m.diff.file(info, spec, p('eof.txt'), {}));
    expect(eof.noNewlineAtEof).toEqual({ old: true, new: true });
    expect(eof.hunks[0]?.lines.at(-1)).toMatchObject({ kind: 'add', text: 'z', noNewline: true });
    const cut = unwrapOk(await m.diff.file(info, spec, p('f.txt'), { maxBytes: 80 }));
    expect(cut.truncated).toBe(true);
    expect(cut.hunks.length).toBeLessThan(2);
  });

  it('file() is NotFound for a path outside the diff', async () => {
    const { m, info, b } = model();
    expect(
      errCode(await m.diff.file(info, { kind: 'commit', oid: b.oid('b') }, p('docs/guide.md'), {})),
    ).toBe('NotFound');
  });

  it('patch streams selected (or all) files in diff order', async () => {
    const { m, info } = model();
    const spec = { kind: 'range' as const, from: rev('light'), to: rev('HEAD') };
    const all = await drain(m.diff.patch(info, spec, [], {}));
    expect(all.map((f) => f.path)).toEqual(['README.md', 'docs/guide.md', 'src/feature.ts']);
    const some = await drain(m.diff.patch(info, spec, [p('src/feature.ts')], {}));
    expect(some.map((f) => f.path)).toEqual(['src/feature.ts']);
    expect(some[0]?.hunks[0]?.lines).toEqual([
      { kind: 'add', text: 'export const f = 1;', newNo: 1 },
    ]);
    const bad = m.diff.patch(info, { kind: 'stash', index: 9 }, [], {});
    await drain(bad);
    expect(errCode(await bad.completion)).toBe('UnknownRevision');
  });

  it('combinedSummary unions files of several commits', async () => {
    const { m, info, b } = model();
    const d = unwrapOk(
      await m.diff.combinedSummary(info, [b.oid('c'), b.oid('f1'), b.oid('b')], {}),
    );
    expect(d.files.map((f) => f.path)).toEqual(['README.md', 'docs/guide.md', 'src/feature.ts']);
    expect(errCode(await m.diff.combinedSummary(info, [unsafeOid('0'.repeat(40))], {}))).toBe(
      'UnknownRevision',
    );
  });
});

describe('InMemoryReadModel: blob', () => {
  it('reads content with the git blob id, sniffed info and truncation', async () => {
    const { m, info } = model();
    const blob = unwrapOk(await m.blob.read(info, rev('HEAD'), p('README.md'), {}));
    expect(new TextDecoder().decode(blob.bytes)).toBe('hello world\n');
    expect(blob.oid).toBe(blobId('sha1', utf8('hello world\n')));
    expect(blob.size).toBe(12);
    expect(blob.truncated).toBe(false);
    expect(blob.info.isBinary).toBe(false);
    const cut = unwrapOk(await m.blob.read(info, rev('HEAD'), p('README.md'), { maxBytes: 5 }));
    expect(new TextDecoder().decode(cut.bytes)).toBe('hello');
    expect(cut.truncated).toBe(true);
    expect(cut.size).toBe(12);
    expect(unwrapOk(await m.blob.info(info, rev('light'), p('README.md'))).size).toBe(6);
  });

  it('NotFound for a missing path, UnknownRevision for a bad revision', async () => {
    const { m, info } = model();
    expect(errCode(await m.blob.read(info, rev('HEAD'), p('nope'), {}))).toBe('NotFound');
    expect(errCode(await m.blob.read(info, rev('nope'), p('README.md'), {}))).toBe(
      'UnknownRevision',
    );
    expect(errCode(await m.blob.info(info, rev('light'), p('docs/guide.md')))).toBe('NotFound');
  });

  it('lsTree lists one level with git modes, types and ids', async () => {
    const { m, info } = model();
    const root = unwrapOk(await m.blob.lsTree(info, rev('HEAD')));
    expect(root.map((e) => `${e.mode} ${e.type} ${e.path}`)).toEqual([
      '100644 blob README.md',
      '040000 tree docs',
      '040000 tree src',
    ]);
    expect(root[0]?.size).toBe(12);
    const src = unwrapOk(await m.blob.lsTree(info, rev('HEAD'), p('src')));
    expect(src.map((e) => e.path)).toEqual(['src/feature.ts', 'src/index.ts']);
    expect(errCode(await m.blob.lsTree(info, rev('HEAD'), p('missing')))).toBe('NotFound');
    expect(errCode(await m.blob.lsTree(info, rev('bad')))).toBe('UnknownRevision');
    // The root tree id is the commit's tree id: both computed as git does.
    const head = unwrapOk(
      await m.log.commit(info, unwrapOk(await m.log.revParse(info, rev('HEAD')))),
    );
    expect(head.tree).toMatch(/^[0-9a-f]{40}$/);
  });

  it('lsTree reports gitlinks and executables', async () => {
    const data = scenarioBuilder()
      .commit('a', { files: { 'run.sh': '#!/bin/sh\n', 'vendor/lib': 'x' } })
      .build();
    const oid = data.commits[0]?.oid ?? '';
    data.modes = { [blobKey(oid, 'run.sh')]: '100755', [blobKey(oid, 'vendor/lib')]: '160000' };
    const m = new InMemoryReadModel(data);
    const root = unwrapOk(await m.blob.lsTree(data.repo, rev('HEAD')));
    expect(root.map((e) => `${e.mode} ${e.type} ${e.path}`)).toEqual([
      '100755 blob run.sh',
      '040000 tree vendor',
    ]);
    const vendor = unwrapOk(await m.blob.lsTree(data.repo, rev('HEAD'), p('vendor')));
    expect(vendor[0]).toMatchObject({ mode: '160000', type: 'commit', path: 'vendor/lib' });
  });
});

describe('InMemoryReadModel: history', () => {
  const renamed = (): ScenarioBuilder =>
    scenarioBuilder()
      .commit('add', { files: { 'old.txt': 'v1\n' } })
      .commit('edit', { files: { 'old.txt': 'v2\n' } })
      .commit('move', { files: { 'old.txt': null, 'new.txt': 'v2\n' } })
      .commit('other', { files: { 'unrelated.txt': 'x\n' } })
      .commit('edit2', { files: { 'new.txt': 'v3\n' } });

  it('follows renames on request', async () => {
    const b = renamed();
    const { m, info } = model(b);
    const followed = await drain(m.history.history(info, p('new.txt'), { follow: true }));
    expect(followed.map((e) => [e.commit.subject, e.status, e.path, e.previousPath])).toEqual([
      ['edit2', 'M', 'new.txt', undefined],
      ['move', 'R', 'new.txt', 'old.txt'],
      ['edit', 'M', 'old.txt', undefined],
      ['add', 'A', 'old.txt', undefined],
    ]);
    const plain = await drain(m.history.history(info, p('new.txt'), { follow: false }));
    expect(plain.map((e) => [e.commit.subject, e.status])).toEqual([
      ['edit2', 'M'],
      ['move', 'A'],
    ]);
  });

  it('limit, skip, since and deletions', async () => {
    const b = renamed().commit('rm', { files: { 'new.txt': null } });
    const { m, info } = model(b);
    const all = await drain(
      m.history.history(info, p('new.txt'), { follow: true, skip: 1, limit: 2 }),
    );
    expect(all.map((e) => e.commit.subject)).toEqual(['edit2', 'move']);
    const del = await drain(m.history.history(info, p('new.txt'), { follow: false, limit: 1 }));
    expect(del[0]?.status).toBe('D');
    const since = await drain(
      m.history.history(info, p('old.txt'), { follow: false, since: rev(b.oid('edit')) }),
    );
    expect(since.map((e) => e.commit.subject)).toEqual(['edit', 'add']);
    const bad = m.history.history(info, p('x'), { follow: false, since: rev('nope') });
    await drain(bad);
    expect(errCode(await bad.completion)).toBe('UnknownRevision');
  });

  it('is empty in an unborn repository', async () => {
    const data = scenarioBuilder().build();
    const m = new InMemoryReadModel(data);
    expect(await drain(m.history.history(data.repo, p('a'), { follow: false }))).toEqual([]);
  });
});

describe('InMemoryReadModel: config', () => {
  it('lists, gets (last value wins, case-insensitive section and name)', async () => {
    const b = rich().config('user.name', 'Override', 'local').config('remote.Origin.url', 'x');
    const { m, info } = model(b);
    expect(unwrapOk(await m.config.get(info, 'USER.NAME'))).toBe('Override');
    expect(unwrapOk(await m.config.get(info, 'remote.Origin.URL'))).toBe('x');
    expect(unwrapOk(await m.config.get(info, 'remote.origin.url'))).toBeNull();
    expect(unwrapOk(await m.config.get(info, 'missing.key'))).toBeNull();
    expect(unwrapOk(await m.config.list(info)).length).toBe(4);
    expect(unwrapOk(await m.config.list(null)).map((e) => e.key)).toEqual(['core.autocrlf']);
  });

  it('set replaces values of the scope; unset removes them; both validate keys', async () => {
    const { m, info } = model();
    unwrapOk(await m.config.set(info, 'core.editor', 'vim', 'local'));
    unwrapOk(await m.config.set(info, 'Core.Editor', 'nano', 'local'));
    unwrapOk(await m.config.set(info, 'core.editor', 'emacs', 'worktree'));
    unwrapOk(await m.config.set(info, 'core.editor', 'ed', 'global'));
    const entries = unwrapOk(await m.config.list(info)).filter(
      (e) => e.key.toLowerCase() === 'core.editor',
    );
    expect(entries.map((e) => [e.value, e.scope, e.origin])).toEqual([
      ['nano', 'local', 'file:/repo/.git/config'],
      ['emacs', 'worktree', 'file:/repo/.git/config.worktree'],
      ['ed', 'global', 'file:~/.gitconfig'],
    ]);
    unwrapOk(await m.config.unset(info, 'core.editor', 'worktree'));
    unwrapOk(await m.config.unset(info, 'never.set', 'local'));
    expect(unwrapOk(await m.config.get(info, 'core.editor'))).toBe('ed');
    for (const bad of ['-c', 'nodot', 'a.', '.a', 'sec.1name', 'sec.na me\n', 'se c.name']) {
      expect(errCode(await m.config.get(info, bad)), bad).toBe('InvalidArgument');
      expect(errCode(await m.config.set(info, bad, 'v', 'local')), bad).toBe('InvalidArgument');
      expect(errCode(await m.config.unset(info, bad, 'local')), bad).toBe('InvalidArgument');
    }
  });

  it('origins use backslashes for Windows repositories', async () => {
    const data = scenarioBuilder({ path: 'C:\\r' }).build();
    data.repo = {
      ...data.repo,
      gitDir: unsafeRepoPath('C:\\r\\.git'),
      commonDir: unsafeRepoPath('C:\\r\\.git'),
    };
    const m = new InMemoryReadModel(data);
    unwrapOk(await m.config.set(data.repo, 'a.b', 'c', 'local'));
    expect(unwrapOk(await m.config.list(data.repo))[0]?.origin).toBe('file:C:\\r\\.git\\config');
  });
});
