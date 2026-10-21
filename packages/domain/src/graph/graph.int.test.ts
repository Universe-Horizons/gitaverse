/**
 * The graph engine on real repositories: `git log` output turned into columnar batches (a
 * minimal stand-in for the M-05 parser), stored, laid out and checked against git itself.
 * The plan lists no integration tests for this pure module; these guard the assumptions the
 * engine makes about git's walk order, parents, refs and containment.
 */
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';

import {
  parseOid,
  parseRefName,
  type HeadState,
  type Oid,
  type Ref,
  type RefName,
} from '../model/index.js';

import { frozenClock, snapshotRows } from './__fixtures__/dag.js';
import { edgeContinuityViolations, laneUniquenessViolations } from './__fixtures__/invariants.js';

import {
  CommitGraphStore,
  LaneLayout,
  NearestBranchResolver,
  RefDecorator,
  RefVisibility,
  noGraphFilters,
  resolveGraphQuery,
  type ColumnarBatch,
  type GraphFilters,
  type LaneRows,
} from './index.js';

let env: IsolatedGitEnv;
const repos: Repo[] = [];

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  for (const r of repos) await r.dispose();
  await env.dispose();
});

async function build(
  f: (b: ReturnType<typeof RepoFixture.in>) => ReturnType<typeof RepoFixture.in>,
): Promise<Repo> {
  const repo = await f(RepoFixture.in(env)).build();
  repos.push(repo);
  return repo;
}

const text = (b: Uint8Array): string => new TextDecoder().decode(b);

async function git(repo: Repo, args: string[]): Promise<string> {
  return text((await repo.git(args)).stdout);
}

function hexBytes(hex: string): Uint8Array {
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i += 1) out[i] = Number.parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  return out;
}

const US = '\x1f';
const FORMAT = ['%H', '%P', '%at', '%aN', '%aE', '%s'].join('%x1f');

interface LogRecord {
  readonly oid: string;
  readonly parents: string[];
}

/** `git log -z` in our graph format, as records and as one columnar batch. */
async function logBatch(
  repo: Repo,
  revs: readonly string[],
  extra: readonly string[] = [],
): Promise<{ records: LogRecord[]; batch: ColumnarBatch }> {
  const out = await git(repo, ['log', '-z', `--format=${FORMAT}`, ...extra, ...revs, '--']);
  const rows = out
    .split('\0')
    .filter((r) => r !== '')
    .map((r) => r.split(US));
  const oidLen = repo.objectFormat === 'sha256' ? 32 : 20;
  const count = rows.length;
  const oids = new Uint8Array(count * oidLen);
  const parentOffsets = new Uint32Array(count + 1);
  const parentList: string[] = [];
  const records: LogRecord[] = [];
  const authorTimes = new Float64Array(count);
  const isMerge = new Uint8Array(count);
  rows.forEach(([oid = '', parents = '', at = '0'], k) => {
    oids.set(hexBytes(oid), k * oidLen);
    parentOffsets[k] = parentList.length;
    const ps = parents.split(' ').filter((p) => p !== '');
    parentList.push(...ps);
    records.push({ oid, parents: ps });
    authorTimes[k] = Number(at);
    isMerge[k] = ps.length > 1 ? 1 : 0;
  });
  parentOffsets[count] = parentList.length;
  const parentOids = new Uint8Array(parentList.length * oidLen);
  parentList.forEach((p, j) => {
    parentOids.set(hexBytes(p), j * oidLen);
  });
  return {
    records,
    batch: {
      count,
      oidLen,
      oids,
      parentOffsets,
      parentOids,
      authorTimes,
      authorNames: rows.map((r) => r[3] ?? ''),
      authorEmails: rows.map((r) => r[4] ?? ''),
      subjects: rows.map((r) => r[5] ?? ''),
      isMerge,
    },
  };
}

function oid(s: string): Oid {
  const r = parseOid(s);
  if (!r.ok) throw new Error(`bad oid ${s}`);
  return r.value;
}

function refName(s: string): RefName {
  const r = parseRefName(s);
  if (!r.ok) throw new Error(`bad ref ${s}`);
  return r.value;
}

async function refsOf(repo: Repo): Promise<{ refs: Ref[]; head: HeadState }> {
  const out = await git(repo, [
    'for-each-ref',
    '--format=%(refname)%00%(objectname)%00%(objecttype)%00%(*objectname)%00%(HEAD)',
  ]);
  const refs: Ref[] = out
    .split('\n')
    .filter((l) => l !== '')
    .map((l) => {
      const [name = '', obj = '', type = 'commit', peeled = '', isHead = ''] = l.split('\0');
      return {
        name: refName(name),
        oid: oid(obj),
        // for-each-ref reports one of these four object types.
        objectType: type as Ref['objectType'],
        ...(peeled === '' ? {} : { peeled: oid(peeled) }),
        isHead: isHead === '*',
      };
    });
  const headOid = (await git(repo, ['rev-parse', 'HEAD'])).trim();
  const sym = await repo.git(['symbolic-ref', '-q', 'HEAD'], { expectFail: true });
  const head: HeadState =
    sym.code === 0
      ? { kind: 'branch', ref: refName(text(sym.stdout).trim()), oid: oid(headOid) }
      : { kind: 'detached', oid: oid(headOid) };
  return { refs, head };
}

async function layout(store: CommitGraphStore, compact = false): Promise<LaneRows> {
  const r = await new LaneLayout(store, { compact }, frozenClock).extend(0, store.length);
  if (!r.ok) throw new Error(r.error.message.fallback);
  return r.value;
}

let history: Repo;

beforeAll(async () => {
  history = await build((b) =>
    b
      .commit('a', { files: { 'README.md': 'hello\n' } })
      .commit('b', { files: { 'path with spaces/ü.txt': 'x\n' } })
      .branch('feature', { checkout: true })
      .commit('f1', {
        files: { 'f.txt': '1\n' },
        author: { name: 'Zoë Ünicode', email: 'zoe@example.com' },
      })
      .commit('f2', { files: { 'f.txt': '2\n' }, message: 'feat: 修正 🎉' })
      .checkout('main')
      .commit('c', { files: { 'README.md': 'hello world\n' } })
      .branch('t1', { at: 'c' })
      .branch('t2', { at: 'c' })
      .checkout('t1')
      .commit('t1c', { files: { 't1.txt': '1\n' } })
      .checkout('t2')
      .commit('t2c', { files: { 't2.txt': '1\n' } })
      .checkout('main')
      .merge('feature', { noFf: true, label: 'm' })
      .merge(['t1', 't2'], { label: 'octo' })
      .tag('v1.0', { at: 'm', message: 'release' })
      .tag('light', { at: 'b' })
      .orphan('gh-pages')
      .commit('g1', { files: { 'index.html': '<p>\r\n' } })
      .checkout('main')
      .branch('old', { at: 'a' }),
  );
});

describe('graph engine on real git output', () => {
  it('stores git log rows and parents exactly as git reports them', async () => {
    const { records, batch } = await logBatch(history, ['--branches', '--tags'], ['--topo-order']);
    const store = new CommitGraphStore({ oidLen: 20, initialCapacity: 4 });
    store.append(batch);
    expect(store.length).toBe(records.length);
    records.forEach((rec, i) => {
      expect(store.oidAt(i)).toBe(rec.oid);
      expect([...store.parentsOf(i)].map((p) => store.oidAt(p))).toEqual(rec.parents);
      expect(store.isMergeAt(i)).toBe(rec.parents.length > 1);
    });
    expect(store.pendingParents()).toEqual([]);
    const octo = store.indexOf(oid(history.oid('octo')));
    expect(store.parentsOf(octo).length).toBe(3);
    const f2 = store.indexOf(oid(history.oid('f2')));
    expect(store.subjectAt(f2)).toBe('feat: 修正 🎉');
    const f1 = store.indexOf(oid(history.oid('f1')));
    expect(store.authors.get(store.authorAt(f1)).name).toBe('Zoë Ünicode');
  });

  it('lays out topo and date order without breaking lane invariants', async () => {
    for (const order of ['--topo-order', '--date-order']) {
      const { batch } = await logBatch(history, ['--branches', '--tags'], [order]);
      const store = new CommitGraphStore({ oidLen: 20 });
      store.append(batch);
      for (const compact of [false, true]) {
        const rows = await layout(store, compact);
        expect(laneUniquenessViolations(rows)).toEqual([]);
        expect(edgeContinuityViolations(store, rows)).toEqual([]);
      }
    }
  });

  it('pages of the walk (-n / --skip) give the same store and rows as one walk', async () => {
    const revs = ['--branches', '--tags'];
    const whole = new CommitGraphStore({ oidLen: 20 });
    whole.append((await logBatch(history, revs, ['--topo-order'])).batch);
    const paged = new CommitGraphStore({ oidLen: 20, initialCapacity: 2 });
    const lay = new LaneLayout(paged, { compact: false }, frozenClock);
    for (let skip = 0; skip < whole.length; skip += 3) {
      const page = await logBatch(history, revs, ['--topo-order', '-n', '3', `--skip=${skip}`]);
      paged.append(page.batch);
      expect((await lay.extend(0, paged.length)).ok).toBe(true);
    }
    expect(paged.length).toBe(whole.length);
    expect(snapshotRows(lay.rows)).toEqual(snapshotRows(await layout(whole)));
  });

  it('prepends new commits on top after a refresh (log new ^old)', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { 'a.txt': 'a\n' } })
        .commit('b', { files: { 'a.txt': 'b\n' } })
        .branch('side', { checkout: true })
        .commit('s', { files: { 's.txt': 's\n' } })
        .checkout('main'),
    );
    const oldTips = (await git(repo, ['rev-parse', 'main', 'side'])).trim().split('\n');
    const store = new CommitGraphStore({ oidLen: 20 });
    store.append((await logBatch(repo, ['--branches'], ['--topo-order'])).batch);
    const lay = new LaneLayout(store, { compact: false }, frozenClock);
    await lay.extend(0, store.length);
    await repo.git(['merge', '--no-ff', '-q', '-m', 'merge side', 'side']);
    await repo.git(['commit', '--allow-empty', '-q', '-m', 'after']);
    const fresh = await logBatch(
      repo,
      ['--branches', ...oldTips.map((t) => `^${t}`)],
      ['--topo-order'],
    );
    expect(fresh.records.length).toBe(2);
    store.prepend(fresh.batch);
    const full = new CommitGraphStore({ oidLen: 20 });
    full.append((await logBatch(repo, ['--branches'], ['--topo-order'])).batch);
    expect(store.length).toBe(full.length);
    for (let r = 0; r < full.length; r += 1) {
      expect(store.oidAt(r)).toBe(full.oidAt(r));
      expect([...store.parentsOf(r)]).toEqual([...full.parentsOf(r)]);
    }
    await lay.extend(0, store.length);
    expect(snapshotRows(lay.rows)).toEqual(snapshotRows(await layout(full)));
  });

  it('resolveGraphQuery tips walk exactly the commits git shows for the same refs', async () => {
    const { refs, head } = await refsOf(history);
    const cases: { filters: GraphFilters; revs: string[] }[] = [
      { filters: noGraphFilters, revs: ['HEAD', '--branches', '--tags'] },
      {
        filters: { hidden: [refName('refs/heads/gh-pages')], soloed: [], hideTags: true },
        revs: ['HEAD', 'main', 'feature', 't1', 't2', 'old'],
      },
      { filters: { hidden: [], soloed: [refName('refs/heads/gh-pages')] }, revs: ['gh-pages'] },
      { filters: { hidden: [], soloed: [], smart: true }, revs: ['main'] },
    ];
    for (const { filters, revs } of cases) {
      const q = resolveGraphQuery(filters, refs, head, 'topo');
      const ours = (await git(history, ['rev-list', '--topo-order', ...q.include])).trim();
      const theirs = (await git(history, ['rev-list', '--topo-order', ...revs])).trim();
      expect(ours.split('\n').sort()).toEqual(theirs.split('\n').sort());
    }
    // first-parent walk: merges keep their isMerge flag, side commits are left out
    const fp = resolveGraphQuery({ ...noGraphFilters, firstParent: true }, refs, head, 'topo');
    expect(fp.firstParent).toBe(true);
    const { batch } = await logBatch(history, ['main'], ['--first-parent', '--topo-order']);
    const store = new CommitGraphStore({ oidLen: 20 });
    store.append(batch);
    expect(store.indexOf(oid(history.oid('f1')))).toBe(-1);
    expect(store.isMergeAt(store.indexOf(oid(history.oid('m'))))).toBe(true);
  });

  it('labels refs at their commits (annotated tags peeled)', async () => {
    const { refs, head } = await refsOf(history);
    const labels = new RefDecorator([]).decorate(refs, head, RefVisibility.all());
    const at = (label: string): string[] =>
      (labels.get(oid(history.oid(label))) ?? []).map((l) => (l.isHead ? `*${l.name}` : l.name));
    expect(at('octo')).toEqual(['*main']);
    expect(at('m')).toEqual(['v1.0']);
    expect(at('f2')).toEqual(['feature']);
    expect(at('a')).toEqual(['old']);
  });

  it('the nearest branch always contains the commit (git branch --contains)', async () => {
    const { batch } = await logBatch(history, ['--branches'], ['--topo-order']);
    const store = new CommitGraphStore({ oidLen: 20 });
    store.append(batch);
    const { refs } = await refsOf(history);
    const tips = new Map<number, RefName[]>();
    for (const r of refs) {
      if (!r.name.startsWith('refs/heads/')) continue;
      const row = store.indexOf(r.oid);
      tips.set(row, [...(tips.get(row) ?? []), r.name]);
    }
    const resolver = new NearestBranchResolver(store, tips);
    for (let row = 0; row < store.length; row += 1) {
      const nearest = resolver.nearest(row);
      const containing = (
        await git(history, ['branch', '--format=%(refname)', '--contains', store.oidAt(row)])
      )
        .trim()
        .split('\n');
      expect(nearest !== undefined && containing.includes(nearest)).toBe(true);
    }
    expect(resolver.nearest(store.indexOf(oid(history.oid('f1'))))).toBe('refs/heads/feature');
    expect(resolver.nearest(store.indexOf(oid(history.oid('t1c'))))).toBe('refs/heads/t1');
    // c is on the first-parent lines of main (2 hops) and t1 (1 hop): the closer tip wins.
    expect(resolver.nearest(store.indexOf(oid(history.oid('c'))))).toBe('refs/heads/t1');
    expect(resolver.nearest(store.indexOf(oid(history.oid('m'))))).toBe('refs/heads/main');
  });

  it('works on a sha256 repository', async () => {
    const repo = await build((b) =>
      b
        .init({ objectFormat: 'sha256' })
        .commit('a', { files: { 'a.txt': 'a\n' } })
        .branch('x', { checkout: true })
        .commit('x1', { files: { 'x.txt': 'x\n' } })
        .checkout('main')
        .commit('b', { files: { 'a.txt': 'b\n' } })
        .merge('x', { noFf: true, label: 'm' }),
    );
    const { records, batch } = await logBatch(repo, ['--branches'], ['--topo-order']);
    const store = new CommitGraphStore({ oidLen: 32 });
    store.append(batch);
    expect(store.oidAt(0)).toHaveLength(64);
    expect(store.oidAt(0)).toBe(records[0]?.oid);
    expect(store.indexOf(oid(repo.oid('m')))).toBe(0);
    const rows = await layout(store);
    expect(laneUniquenessViolations(rows)).toEqual([]);
    expect(edgeContinuityViolations(store, rows)).toEqual([]);
  });
});
