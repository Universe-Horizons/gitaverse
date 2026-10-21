/**
 * Edge-case catalogue of the CLI read engine on real git: large ref sets, capability fallbacks,
 * internal refs, stashes, linked worktrees, init, blob streaming and truncation, locked files,
 * awkward paths, cancellation mid-stream.
 */
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { performance } from 'node:perf_hooks';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import {
  oidFromBytes,
  unsafeOid,
  unsafeRefName,
  unsafeRepoRelativePath,
  unsafeRevspec,
  type Ref,
} from '@git-averse/domain';
import {
  LargeRepoGenerator,
  RepoFixture,
  isOs,
  makeIsolatedGitEnv,
  scenarios,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';
import type { ColumnarBatch } from '@git-averse/ports';

import { drain, errCode, unwrap } from './__fixtures__/helpers.js';
import { intStack, type IntStack } from './__fixtures__/int-stack.js';
import type { GitCliReadEngine } from './engine.js';

const rev = unsafeRevspec;
const path = unsafeRepoRelativePath;
const ref = unsafeRefName;
const dec = (b: Uint8Array): string => new TextDecoder().decode(b);

let env: IsolatedGitEnv;
let stack: IntStack;
const cleanups: (() => Promise<void>)[] = [];

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  stack = await intStack(env);
});

afterAll(async () => {
  for (const c of cleanups.reverse()) await c();
  await env.dispose();
});

async function engineFor(
  repo: Repo,
  o: Parameters<IntStack['engine']>[0] = {},
): Promise<{ engine: GitCliReadEngine; info: Awaited<ReturnType<typeof discover>> }> {
  const engine = stack.engine(o);
  cleanups.push(() => engine.dispose());
  return { engine, info: await discover(engine, repo.path) };
}

async function discover(engine: GitCliReadEngine, p: string) {
  return unwrap(await engine.discovery.discover(p));
}

async function build(
  recipe: (b: ReturnType<typeof RepoFixture.in>) => ReturnType<typeof RepoFixture.in>,
): Promise<Repo> {
  const repo = await recipe(RepoFixture.in(env)).build();
  cleanups.push(() => repo.dispose());
  return repo;
}

describe('refs', () => {
  it('lists 10k tags in under a second', async () => {
    const repo = await build((b) => b.commit('a', { files: { 'a.txt': 'a\n' } }));
    const oid = repo.oid('a');
    const lines: string[] = [];
    for (let i = 0; i < 10_000; i++)
      lines.push(`create refs/tags/t${String(i).padStart(5, '0')} ${oid}`);
    await repo.git(['update-ref', '--stdin'], { stdin: `${lines.join('\n')}\n` });
    const { engine, info } = await engineFor(repo);
    unwrap(await engine.refs.list(info, { patterns: ['refs/heads/'] })); // warm-up spawn
    const started = performance.now();
    const refs = unwrap(await engine.refs.list(info));
    const elapsed = performance.now() - started;
    expect(refs.filter((r) => r.name.startsWith('refs/tags/'))).toHaveLength(10_000);
    expect(elapsed).toBeLessThan(1000);
    const enriched = unwrap(
      await engine.refs.enrich(
        info,
        refs.map((r) => r.name),
        ['aheadBehindHead'],
      ),
    );
    expect(enriched).toHaveLength(10_001);
  });

  it('the rev-list fallback (aheadBehindFormat=false) gives identical refs', async () => {
    for (const name of [
      'basic',
      'octopus',
      'orphan',
      'tracked-branch',
      'worktrees',
      'detached',
      'bare',
    ] as const) {
      const repo = await build(scenarios[name]);
      const modern = await engineFor(repo, { capabilitiesOverride: { aheadBehindFormat: true } });
      const legacy = await engineFor(repo, { capabilitiesOverride: { aheadBehindFormat: false } });
      expect(legacy.engine.capabilities.aheadBehindFormat).toBe(false);
      const names = unwrap(await modern.engine.refs.list(modern.info)).map((r) => r.name);
      const a = unwrap(
        await modern.engine.refs.enrich(modern.info, names, ['aheadBehindHead', 'annotation']),
      );
      const b = unwrap(
        await legacy.engine.refs.enrich(legacy.info, names, ['aheadBehindHead', 'annotation']),
      );
      expect(b, name).toEqual(a);
      expect(a.filter((r: Ref) => r.aheadBehindHead !== undefined).length).toBe(a.length);
    }
  });

  it('refs/git-averse/* is never returned nor walked', async () => {
    const repo = await build(scenarios.basic);
    await repo.writeFile('internal.txt', 'snapshot\n');
    await repo.git(['add', '--', 'internal.txt']);
    const tree = dec((await repo.git(['write-tree'])).stdout).trim();
    const snapshot = dec(
      (await repo.git(['commit-tree', '-m', 'undo snapshot', '-p', repo.oid('c'), tree])).stdout,
    ).trim();
    await repo.git(['update-ref', 'refs/git-averse/undo', snapshot]);
    await repo.git(['reset', '-q']);
    const { engine, info } = await engineFor(repo);
    const refs = unwrap(await engine.refs.list(info));
    expect(refs.some((r) => r.name.startsWith('refs/git-averse/'))).toBe(false);
    expect(unwrap(await engine.refs.list(info, { patterns: ['refs/git-averse/'] }))).toEqual([]);
    expect(
      unwrap(await engine.refs.enrich(info, [ref('refs/git-averse/undo')], ['annotation'])),
    ).toEqual([]);
    const all = await drain(engine.log.search(info, { refs: 'all' }));
    expect(all.map((c) => c.subject)).not.toContain('undo snapshot');
    expect(
      unwrap(await engine.log.containingRefs(info, unsafeOid(repo.oid('c')), 'branch')),
    ).toEqual(['refs/heads/main']);
    // The snapshot itself is still readable by id (the undo journal needs it).
    expect(unwrap(await engine.log.commit(info, unsafeOid(snapshot))).subject).toBe(
      'undo snapshot',
    );
  });

  it('stash entries and their diffs', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { 'README.md': 'hello\n' } })
        .stash({ message: 'first', files: { 'README.md': 'one\n' } })
        .stash({
          message: 'second',
          files: { 'README.md': 'two\n', 'new.txt': 'n\n' },
          includeUntracked: true,
        }),
    );
    const { engine, info } = await engineFor(repo);
    const stashes = unwrap(await engine.refs.stashes(info));
    expect(stashes.map((s) => [s.index, s.message])).toEqual([
      [0, 'On main: second'],
      [1, 'On main: first'],
    ]);
    expect(stashes[0]?.untrackedOid).toBeDefined();
    expect(stashes[1]?.untrackedOid).toBeUndefined();
    expect(stashes.every((s) => s.baseOid === repo.oid('a'))).toBe(true);
    const diff = unwrap(await engine.diff.summary(info, { kind: 'stash', index: 1 }, {}));
    expect(diff.files.map((f) => [f.status, f.path])).toEqual([['M', 'README.md']]);
    const file = unwrap(
      await engine.diff.file(info, { kind: 'stash', index: 0 }, path('README.md'), {}),
    );
    expect(file.hunks.flatMap((h) => h.lines.map((l) => `${l.kind}:${l.text}`))).toEqual([
      'del:hello',
      'add:two',
    ]);
    const st = unwrap(await engine.status.status(info, { untracked: 'all' }));
    expect(st.stashCount).toBe(2);
  });

  it('a local upstream whose name contains "/" stays a local branch', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { 'a.txt': 'a\n' } })
        .branch('feature/x')
        .commit('b', { files: { 'b.txt': 'b\n' } }),
    );
    await repo.git(['branch', '--set-upstream-to=feature/x', 'main']);
    const { engine, info } = await engineFor(repo);
    const st = unwrap(await engine.status.status(info, { untracked: 'all' }));
    expect(st.upstream).toEqual({ ref: 'refs/heads/feature/x', ahead: 1, behind: 0 });
    const main = unwrap(await engine.refs.list(info, { patterns: ['refs/heads/main'] }))[0];
    expect(main?.upstream).toBe('refs/heads/feature/x');
  });
});

describe('discovery', () => {
  it('linked worktrees: their own worktree, HEAD and status, the shared common dir', async () => {
    const repo = await build(scenarios.worktrees);
    const { engine, info } = await engineFor(repo);
    const feature = unwrap(await engine.refs.list(info, { patterns: ['refs/heads/feature'] }))[0];
    const wtPath = feature?.worktreePath;
    if (wtPath === undefined) throw new Error('worktree path missing');
    const wt = await discover(engine, wtPath);
    expect(wt.worktree).toBe(wtPath);
    expect(wt.commonDir).toBe(info.commonDir);
    expect(wt.gitDir).not.toBe(info.gitDir);
    expect(wt.id).toBe(info.id);
    expect(unwrap(await engine.discovery.head(wt))).toEqual({
      kind: 'branch',
      ref: 'refs/heads/feature',
      oid: repo.oid('b'),
    });
    await writeFile(join(wtPath, 'wt-only.txt'), 'x\n');
    const st = unwrap(await engine.status.status(wt, { untracked: 'all' }));
    expect(st.entries.map((e) => e.path)).toEqual(['wt-only.txt']);
    expect(unwrap(await engine.status.status(info, { untracked: 'all' })).entries).toEqual([]);
    // Object reads resolve HEAD in the worktree they are asked about (main is at c, wt-1 at b).
    const poolsBefore = stack.pools.length;
    const guide = path('docs/guide.md');
    expect(dec(unwrap(await engine.blob.read(info, rev('HEAD'), guide, {})).bytes)).toBe(
      '# Guide\n',
    );
    expect(errCode(await engine.blob.read(wt, rev('HEAD'), guide, {}))).toBe('NotFound');
    expect(unwrap(await engine.blob.lsTree(wt, rev('HEAD'))).map((e) => e.path)).toEqual([
      'README.md',
      'src',
    ]);
    expect(unwrap(await engine.diff.summary(wt, { kind: 'head' }, {})).files).toEqual([]);
    // One pool per worktree, not one per repository id.
    expect(stack.pools.length - poolsBefore).toBe(2);
  });

  it('init: plain, bare, sha256 and initial branch; bad branch names are refused', async () => {
    const root = join(env.home, 'init-target');
    await mkdir(root, { recursive: true });
    const engine = stack.engine();
    cleanups.push(() => engine.dispose());
    const plain = unwrap(await engine.discovery.init(join(root, 'plain'), {}));
    expect(plain.isBare).toBe(false);
    expect(unwrap(await engine.discovery.head(plain))).toEqual({
      kind: 'unborn',
      ref: 'refs/heads/main',
    });
    const bare = unwrap(await engine.discovery.init(join(root, 'bare.git'), { bare: true }));
    expect(bare.isBare).toBe(true);
    expect(bare.worktree).toBeNull();
    const sha = unwrap(
      await engine.discovery.init(join(root, 'sha 256 ü'), {
        objectFormat: 'sha256',
        initialBranch: 'trunk',
      }),
    );
    expect(sha.objectFormat).toBe('sha256');
    expect(unwrap(await engine.discovery.head(sha)).ref).toBe('refs/heads/trunk');
    expect(
      errCode(await engine.discovery.init(join(root, 'x'), { initialBranch: 'bad..name' })),
    ).toBe('InvalidArgument');
    expect(errCode(await engine.discovery.init(join(root, 'y'), { initialBranch: '-c' }))).toBe(
      'InvalidArgument',
    );
    expect(errCode(await engine.discovery.init('relative', {}))).toBe('InvalidArgument');
  });

  it('a directory outside any repository is NotARepository', async () => {
    const outside = join(env.home, 'not-a-repo');
    await mkdir(outside, { recursive: true });
    const engine = stack.engine();
    cleanups.push(() => engine.dispose());
    expect(errCode(await engine.discovery.discover(outside))).toBe('NotARepository');
  });
});

describe('blobs', () => {
  it('streams blobs above inlineMaxBytes with the truncation flag', async () => {
    const big = new Uint8Array(200_000);
    for (let i = 0; i < big.length; i++) big[i] = 97 + (i % 26);
    const repo = await build((b) =>
      b.commit('a', { files: { 'big.txt': big, 'small.txt': 'small\n' } }),
    );
    const { engine, info } = await engineFor(repo, { inlineMaxBytes: 1024 });
    const full = unwrap(await engine.blob.read(info, rev('HEAD'), path('big.txt'), {}));
    expect(full.size).toBe(200_000);
    expect(full.truncated).toBe(false);
    expect(full.bytes).toEqual(big);
    const cut = unwrap(
      await engine.blob.read(info, rev('HEAD'), path('big.txt'), { maxBytes: 5000 }),
    );
    expect(cut.bytes).toEqual(big.subarray(0, 5000));
    expect(cut).toMatchObject({ size: 200_000, truncated: true });
    expect(unwrap(await engine.blob.info(info, rev('HEAD'), path('big.txt')))).toEqual({
      isBinary: false,
      size: 200_000,
    });
    const small = unwrap(
      await engine.blob.read(info, rev('HEAD'), path('small.txt'), { maxBytes: 3 }),
    );
    expect(dec(small.bytes)).toBe('sma');
    expect(small.truncated).toBe(true);
    // Small objects stay in the long-lived pool process; the big one used a dedicated cat-file.
    const catFiles = stack.spawner.spawned.filter((a) => a.includes('cat-file'));
    expect(catFiles.some((a) => a.includes('--batch-command'))).toBe(true);
    expect(catFiles.some((a) => a.includes('blob'))).toBe(true);
  });

  it.runIf(!isOs('win32'))('paths with a line break are read through rev-parse', async () => {
    const repo = await build((b) =>
      b.commit('a', { files: { 'line\nbreak.txt': 'lf name\n', 'tab\tname.txt': 'tab\n' } }),
    );
    const { engine, info } = await engineFor(repo);
    const r = unwrap(await engine.blob.read(info, rev('HEAD'), path('line\nbreak.txt'), {}));
    expect(dec(r.bytes)).toBe('lf name\n');
    expect(errCode(await engine.blob.read(info, rev('HEAD'), path('missing\nname'), {}))).toBe(
      'NotFound',
    );
    expect(
      dec(unwrap(await engine.blob.read(info, rev('HEAD'), path('tab\tname.txt'), {})).bytes),
    ).toBe('tab\n');
    const files = unwrap(
      await engine.diff.summary(info, { kind: 'commit', oid: unsafeOid(repo.oid('a')) }, {}),
    );
    expect(files.files.map((f) => f.path).sort()).toEqual(['line\nbreak.txt', 'tab\tname.txt']);
    const history = await drain(
      engine.history.history(info, path('line\nbreak.txt'), { follow: false }),
    );
    expect(history).toHaveLength(1);
  });
});

describe('status and diffs', () => {
  it('a locked config file makes config.set fail with Io', async () => {
    const repo = await build(scenarios.basic);
    await writeFile(join(repo.gitDir, 'config.lock'), '');
    const { engine, info } = await engineFor(repo);
    expect(errCode(await engine.config.set(info, 'gitaverse.x', 'y', 'local'))).toBe('Io');
  });

  it('index.lock: status and worktree diffs still read', async () => {
    const repo = await build(scenarios['index-locked']);
    await repo.writeFile('README.md', 'changed\n');
    const { engine, info } = await engineFor(repo);
    const st = unwrap(await engine.status.status(info, { untracked: 'all' }));
    expect(st.entries.map((e) => `${e.index}${e.worktree} ${e.path}`)).toEqual(['.M README.md']);
    const diff = unwrap(await engine.diff.summary(info, { kind: 'worktree' }, {}));
    expect(diff.files.map((f) => f.path)).toEqual(['README.md']);
  });

  it('an unborn branch with staged files diffs HEAD against the empty tree', async () => {
    const repo = await build(scenarios.empty);
    await repo.writeFile('first.txt', 'first\n');
    await repo.git(['add', '--', 'first.txt']);
    const { engine, info } = await engineFor(repo);
    const head = unwrap(await engine.diff.summary(info, { kind: 'head' }, {}));
    expect(head.files.map((f) => [f.status, f.path])).toEqual([['A', 'first.txt']]);
    const file = unwrap(await engine.diff.file(info, { kind: 'head' }, path('first.txt'), {}));
    expect(file.hunks[0]?.lines.map((l) => l.text)).toEqual(['first']);
  });

  it('whitespace options and algorithms change what a diff reports', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { 'w.txt': 'a b\nc\n' } })
        .commit('b', { files: { 'w.txt': 'a  b \nc\n' } }),
    );
    const { engine, info } = await engineFor(repo);
    const spec = { kind: 'commit', oid: unsafeOid(repo.oid('b')) } as const;
    expect(unwrap(await engine.diff.summary(info, spec, {})).files).toHaveLength(1);
    const all = unwrap(
      await engine.diff.file(info, spec, path('w.txt'), { ignoreWhitespace: 'all' }),
    );
    expect(all.hunks).toEqual([]);
    const change = unwrap(
      await engine.diff.file(info, spec, path('w.txt'), { ignoreWhitespace: 'change' }),
    );
    expect(change.hunks).toEqual([]);
    const eol = unwrap(
      await engine.diff.file(info, spec, path('w.txt'), { ignoreWhitespace: 'eol' }),
    );
    expect(eol.hunks).toHaveLength(1);
    for (const algorithm of ['myers', 'minimal', 'patience', 'histogram'] as const) {
      expect(
        unwrap(await engine.diff.file(info, spec, path('w.txt'), { algorithm })).hunks,
      ).toHaveLength(1);
    }
  });

  it('copies are reported only on request', async () => {
    const body = 'a line long enough to make copy detection reliable\n'.repeat(20);
    const repo = await build((b) =>
      b
        .commit('a', { files: { 'src.txt': body } })
        .commit('b', { files: { 'copy.txt': body, 'src.txt': `${body}x\n` } }),
    );
    const { engine, info } = await engineFor(repo);
    const spec = { kind: 'commit', oid: unsafeOid(repo.oid('b')) } as const;
    const plain = unwrap(await engine.diff.summary(info, spec, {}));
    expect(plain.files.find((f) => f.path === 'copy.txt')?.status).toBe('A');
    const copies = unwrap(
      await engine.diff.summary(info, spec, { copies: true, renameLimit: 100 }),
    );
    expect(copies.files.find((f) => f.path === 'copy.txt')).toMatchObject({
      status: 'C',
      origPath: 'src.txt',
    });
  });
});

describe('streams on a large history', () => {
  let repo: Repo;
  beforeAll(async () => {
    repo = await LargeRepoGenerator.generate(
      { commits: 3000, branches: 2, files: 50, seed: 7, cacheDir: join(env.home, 'large-cache') },
      env,
    );
    cleanups.push(() => repo.dispose());
  }, 120_000);

  it('graph batches stream with back-pressure; cancelling mid-stream kills git', async () => {
    const { engine, info } = await engineFor(repo, { graphBatchSize: 100 });
    const stream = engine.graph.stream(info, {
      include: [rev('main')],
      exclude: [],
      order: 'topo',
    });
    const seen: ColumnarBatch[] = [];
    for await (const b of stream) {
      seen.push(b);
      if (seen.length === 2) break;
    }
    const done = await stream.completion;
    expect(errCode(done)).toBe('Cancelled');
    expect(seen.map((b) => b.count)).toEqual([100, 100]);
    const full = await drain(
      engine.graph.stream(info, { include: [rev('main')], exclude: [], order: 'date' }),
    );
    expect(full.reduce((n, b) => n + b.count, 0)).toBe(3000);
    expect(unwrap(oidFromBytes(full[0]?.oids.subarray(0, 20) ?? new Uint8Array()))).toBe(
      unwrap(await engine.log.revParse(info, rev('main'))),
    );
  });

  it('an abort signal mid-stream cancels a search with partial results', async () => {
    const { engine, info } = await engineFor(repo);
    const ac = new AbortController();
    const stream = engine.log.search(info, {}, { signal: ac.signal });
    let n = 0;
    for await (const c of stream) {
      expect(c.oid).toHaveLength(40);
      if (++n === 10) ac.abort();
    }
    const done = await stream.completion;
    expect(errCode(done)).toBe('Cancelled');
    if (!done.ok) expect(done.error.details['partial']).toBe(true);
  });

  it('client-side search filters stop git once the limit is reached', async () => {
    const { engine, info } = await engineFor(repo);
    const hits = await drain(
      engine.log.search(info, { text: 'Fixture', textIn: ['author'], limit: 5, skip: 2 }),
    );
    expect(hits).toHaveLength(5);
    const all = await drain(engine.log.search(info, { limit: 7 }));
    expect(hits.map((h) => h.oid)).toEqual(all.slice(2, 7).map((h) => h.oid));
  });

  it('commits() loads many ids in one process', async () => {
    const { engine, info } = await engineFor(repo);
    const oids = (await drain(engine.log.search(info, { limit: 500 }))).map((c) => c.oid);
    const before = stack.spawner.spawned.length;
    const commits = unwrap(await engine.log.commits(info, [...oids].reverse()));
    expect(commits.map((c) => c.oid)).toEqual([...oids].reverse());
    expect(stack.spawner.spawned.length - before).toBe(1);
  });
});
