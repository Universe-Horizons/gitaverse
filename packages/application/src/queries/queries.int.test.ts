/**
 * Query services on real repositories (git-fixtures) through the real git CLI engine (see
 * `__fixtures__/real-repo.ts`), commit-graph maintenance included.
 */
import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import type { TestSession } from '@git-averse/application-testing';
import {
  encodeText,
  refTarget,
  unsafeRepoRelativePath,
  unsafeRevspec,
  type Oid,
} from '@git-averse/domain';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  scenarios,
  withExternalGit,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';
import { RecordingLogger } from '@git-averse/testing';

import { CommitGraphMaintenance } from '../session/index.js';

import { openOpts } from './__fixtures__/harness.js';
import { realSession } from './__fixtures__/real-repo.js';
import { BlobService } from './blob-service.js';
import { CommitGraphService, type GraphEvents } from './commit-graph-service.js';
import { CommitSearchService } from './commit-search-service.js';
import { DiffService } from './diff-service.js';
import { DomainGraphLayout } from './domain-graph-layout.js';
import { FileHistoryService } from './file-history-service.js';
import { RefsService } from './refs-service.js';
import { StatusService } from './status-service.js';

let env: IsolatedGitEnv;
const cleanup: (() => Promise<void>)[] = [];

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});

afterEach(async () => {
  for (const fn of cleanup.splice(0).reverse()) await fn();
});

afterAll(async () => {
  await env.dispose();
});

async function build(b: { build(): Promise<Repo> }): Promise<Repo> {
  const repo = await b.build();
  cleanup.push(() => repo.dispose());
  return repo;
}

async function session(repo: Repo) {
  const r = await realSession(repo);
  cleanup.push(() => r.s.dispose());
  return r;
}

function services(s: TestSession) {
  const refs = new RefsService();
  const status = new StatusService();
  const maintenance = new CommitGraphMaintenance();
  const graph = new CommitGraphService({
    layout: DomainGraphLayout.factory(s.clock),
    maintenance,
    clock: s.clock,
    logger: new RecordingLogger(),
    refs,
    status,
  });
  cleanup.push(async () => {
    graph.dispose();
    await maintenance.whenIdle();
  });
  return { refs, status, graph, maintenance };
}

function must<T>(r: { ok: true; value: T } | { ok: false; error: { code: string } }): T {
  if (!r.ok) throw new Error(`unexpected ${r.error.code}`);
  return r.value;
}

describe('query services on real repositories', () => {
  it('graph, refs and status stay consistent after fixture edits', async () => {
    const repo = await build(scenarios.basic(RepoFixture.in(env)));
    const { s, sync } = await session(repo);
    const { refs, status, graph } = services(s);
    const h = must(await graph.open(s, openOpts({ order: 'topo' })));
    const consistent = async (handle: string) => {
      const view = must(await refs.list(s));
      const st = must(await status.get(s));
      const top = must(graph.rows(handle, 0, 50)).rows.filter((r) => r.synthetic === undefined);
      const main = view.local.find((r) => r.name === 'refs/heads/main');
      expect(main).toBeDefined();
      if (main === undefined) return;
      expect(st.head.oid).toBe(refTarget(main));
      expect(top.find((r) => r.labels.some((l) => l.name === 'main'))?.oid).toBe(refTarget(main));
      for (const ref of [...view.local, ...view.tags]) {
        expect(top.some((r) => r.oid === refTarget(ref))).toBe(true);
      }
      return st;
    };
    const before = await consistent(h.id);
    expect(before?.entries).toEqual([]);

    await repo.writeFile('README.md', 'edited\n');
    await repo.writeFile('notes/new file é.txt', 'new\n');
    await sync(['worktree']);
    const dirty = must(await status.get(s));
    expect(dirty.entries.map((e) => [e.path, e.index, e.worktree])).toEqual([
      ['README.md', '.', 'M'],
      ['notes/new file é.txt', '?', '?'],
    ]);

    await withExternalGit(repo, async (git) => {
      await git(['add', '-A']);
      await git(['commit', '-m', 'edit']);
    });
    await sync(['refs', 'head', 'index', 'worktree']);
    await graph.whenIdle();
    const reopened = must(await graph.open(s, openOpts({ order: 'topo' })));
    const after = await consistent(reopened.id);
    expect(after?.entries).toEqual([]);
    expect(must(graph.rows(reopened.id, 0, 1)).rows[0]?.subject).toBe('edit');
  });

  it('a commit made by another tool yields graph.replaced whose anchorMap keeps the selection', async () => {
    const repo = await build(scenarios.basic(RepoFixture.in(env)));
    const { s, sync } = await session(repo);
    const { graph } = services(s);
    const replaced: GraphEvents['graph.replaced'][] = [];
    graph.events.on('graph.replaced', (e) => replaced.push(e));
    const h = must(await graph.open(s, openOpts({ order: 'topo' })));
    const window = must(graph.rows(h.id, 0, 10)).rows;
    const selectedRow = 1;
    const selected = window[selectedRow]!.oid;
    await withExternalGit(repo, async (git) => {
      await git(['commit', '--allow-empty', '-m', 'from the terminal']);
    });
    await sync(['refs', 'head']);
    await graph.whenIdle();
    expect(replaced).toHaveLength(1);
    const e = replaced[0];
    if (e === undefined) return;
    expect(e.old).toBe(h.id);
    const row = e.anchorMap.get(selected);
    expect(row).toBe(selectedRow + 1);
    const rows = must(graph.rows(e.new.id, 0, 10)).rows;
    expect(rows[0]?.subject).toBe('from the terminal');
    expect(rows[row ?? -1]?.oid).toBe(selected);
    expect(e.new.total).toBe(h.total + 1);
  });

  it('without a commit-graph the graph opens in date order and schedules one; then topo', async () => {
    const repo = await build(scenarios.basic(RepoFixture.in(env)));
    const { s } = await session(repo);
    const { graph, maintenance } = services(s);
    const first = must(await graph.open(s, openOpts({ order: 'auto' })));
    expect(first).toMatchObject({ order: 'date', commitGraph: 'absent' });
    await maintenance.whenIdle();
    expect(s.recorded.events.ofType('lock.writeStart')).toContainEqual({ touches: ['objects'] });
    const second = must(await graph.open(s, openOpts({ order: 'auto' })));
    expect(second).toMatchObject({ order: 'topo', commitGraph: 'present' });
  });

  it('combinedSummary with includeWip unions selected commits and uncommitted changes', async () => {
    const repo = await build(
      RepoFixture.in(env)
        .commit('a', { files: { 'a.txt': 'a\n', 'd.txt': 'd\n' } })
        .commit('b', { files: { 'b.txt': 'b\n' } })
        .commit('c', { files: { 'c.txt': 'c\n', 'a.txt': 'a2\n' } }),
    );
    await repo.writeFile('wip file.txt', 'wip\n');
    await repo.writeFile('d.txt', 'd changed\n');
    await repo.writeFile('b.txt', 'b changed\r\n');
    const { s } = await session(repo);
    const diffs = new DiffService();
    const oids = [repo.oid('b'), repo.oid('c')].map((x) => x as Oid);
    const commits = must(await diffs.combinedSummary(s, oids, { includeWip: false }));
    expect(commits.files.map((f) => [f.path, f.status])).toEqual([
      ['a.txt', 'M'],
      ['b.txt', 'A'],
      ['c.txt', 'A'],
    ]);
    const wip = must(await diffs.combinedSummary(s, oids, { includeWip: true }));
    // The WIP side is the engine's `head` diff (`git diff HEAD`): tracked changes only, so the
    // untracked `wip file.txt` is not listed (the in-memory read model used to include it).
    expect(wip.files.map((f) => [f.path, f.status])).toEqual([
      ['a.txt', 'M'],
      ['b.txt', 'A'],
      ['c.txt', 'A'],
      ['d.txt', 'M'],
    ]);
    const file = must(
      await diffs.file(s, { kind: 'worktree' }, unsafeRepoRelativePath('b.txt'), {}),
    );
    expect(file.hunks.flatMap((h) => h.lines.map((l) => l.kind))).toEqual(['del', 'add']);
    expect(file.words).toHaveLength(1);
  });

  it('file history follows a rename', async () => {
    const repo = await build(scenarios.renames(RepoFixture.in(env)));
    const { s } = await session(repo);
    const page = must(
      await new FileHistoryService().page(s, unsafeRepoRelativePath('new-name.txt')),
    );
    expect(page.items.map((e) => [e.status, e.path, e.previousPath])).toEqual([
      ['R', 'new-name.txt', 'old-name.txt'],
      ['A', 'old-name.txt', undefined],
    ]);
  });

  it('decodes UTF-16 and CRLF blobs written by git', async () => {
    const repo = await build(
      RepoFixture.in(env).commit('a', {
        files: {
          'utf16 le.txt': encodeText('héllo\r\nwörld\r\n', 'utf-16le', true),
          'utf16be.txt': encodeText('plain words in big endian\n', 'utf-16be', false),
        },
      }),
    );
    const { s } = await session(repo);
    const blobs = new BlobService();
    const le = must(
      await blobs.read(s, unsafeRevspec('HEAD'), unsafeRepoRelativePath('utf16 le.txt'), {
        maxBytes: 1 << 16,
      }),
    );
    expect(le.text).toMatchObject({
      encoding: 'utf-16le',
      bom: true,
      content: 'héllo\r\nwörld\r\n',
      eol: 'crlf',
    });
    const be = must(
      await blobs.read(s, unsafeRevspec('HEAD'), unsafeRepoRelativePath('utf16be.txt'), {
        maxBytes: 1 << 16,
      }),
    );
    expect(be.text).toMatchObject({ encoding: 'utf-16be', content: 'plain words in big endian\n' });

    const crlfRepo = await build(scenarios.crlf(RepoFixture.in(env)));
    const crlf = await session(crlfRepo);
    const win = must(
      await blobs.read(crlf.s, unsafeRevspec('HEAD'), unsafeRepoRelativePath('windows.txt'), {
        maxBytes: 100,
      }),
    );
    expect(win.text?.eol).toBe('crlf');
    const mixed = must(
      await blobs.read(crlf.s, unsafeRevspec('HEAD'), unsafeRepoRelativePath('mixed.txt'), {
        maxBytes: 100,
      }),
    );
    expect(mixed.text?.eol).toBe('mixed');
  });

  it('search by -S finds the fixture change', async () => {
    const repo = await build(
      RepoFixture.in(env)
        .commit('a', { files: { 'src/x.ts': 'const a = 1;\n' } })
        .commit('needle', { files: { 'src/x.ts': 'const a = 1;\nconst needle = 2;\n' } })
        .commit('c', { files: { 'other.txt': 'needle in a comment? no: message only\n' } }),
    );
    const { s } = await session(repo);
    const search = new CommitSearchService();
    const r = must(await search.search(s, { pickaxe: { text: 'const needle' } }));
    expect(r.items.map((c) => c.oid)).toEqual([repo.oid('needle')]);
    const regex = must(
      await search.search(s, { pickaxe: { text: 'needle = [0-9]', regex: true } }),
    );
    expect(regex.items.map((c) => c.oid)).toEqual([repo.oid('needle')]);
  });
});
