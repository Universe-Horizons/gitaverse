/**
 * The search index and the author index on real repositories (git-fixtures) through the real
 * git CLI engine: provider listings, incremental updates driven by real commands, the command
 * registry, author filter patterns that git itself accepts, and a 100k-path index.
 */
import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { openLocalStack, type LocalStack } from '@git-averse/application-testing';
import { RepoFixture, makeIsolatedGitEnv, type IsolatedGitEnv } from '@git-averse/git-fixtures';

import { CommitSearchService, RefsService } from '../queries/index.js';

import { FakeProvider, entry } from './__fixtures__/fakes.js';
import { AuthorIndex } from './author-index.js';
import { branchProvider, commandProvider, fileProvider, tagProvider } from './providers.js';
import { SearchIndex } from './search-index.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const stacks: LocalStack[] = [];
const indexes: SearchIndex[] = [];
afterEach(async () => {
  for (const i of indexes.splice(0)) i.dispose();
  for (const s of stacks.splice(0)) await s.dispose();
});

async function open(
  build: (b: ReturnType<typeof RepoFixture.in>) => ReturnType<typeof RepoFixture.in>,
): Promise<LocalStack> {
  const s = await openLocalStack(build(RepoFixture.in(env)));
  stacks.push(s);
  return s;
}

function indexFor(s: LocalStack): SearchIndex {
  const refs = new RefsService();
  const index = new SearchIndex({
    providers: [
      branchProvider(refs),
      tagProvider(refs),
      fileProvider(),
      commandProvider(s.registry),
    ],
  });
  indexes.push(index);
  return index;
}

async function waitFor(cond: () => boolean, what: string, ms = 5000): Promise<void> {
  const end = Date.now() + ms;
  while (!cond()) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 10));
  }
}

const ids = (hits: readonly { id: string }[]): string[] => hits.map((h) => h.id);

const base = (b: ReturnType<typeof RepoFixture.in>) =>
  b
    .commit('a', {
      files: {
        'README.md': 'hello\n',
        'src/app/main.ts': 'x\n',
        'src/app/util.ts': 'x\n',
        'docs/guide.md': 'x\n',
        'notes with spaces.txt': 'x\n',
        '-dash.txt': 'x\n',
        'src/日本語.ts': 'x\n',
      },
    })
    .tag('v1', { at: 'a' })
    .tag('v2-annotated', { at: 'a', message: 'release 2' })
    .branch('feature/login', { at: 'a' })
    .branch('topic', { at: 'a' });

describe('SearchIndex on a real repository', () => {
  it('indexes branches, tags, files and commands, and finds them fuzzily', async () => {
    const s = await open(base);
    await s.repo.git(['update-ref', 'refs/remotes/origin/main', 'HEAD']);
    const index = indexFor(s);
    const r = await index.rebuild(s.session);
    expect(r.ok && r.value.failures).toEqual([]);
    expect(ids(index.query('login', { kinds: ['branch'] }))).toEqual(['refs/heads/feature/login']);
    expect(ids(index.query('om', { kinds: ['branch'] }))).toContain('refs/remotes/origin/main');
    expect(ids(index.query('v2', { kinds: ['tag'] }))).toEqual(['refs/tags/v2-annotated']);
    expect(ids(index.query('mainTs', { kinds: ['file'] }))[0]).toBe('src/app/main.ts');
    expect(ids(index.query('日本', { kinds: ['file'] }))).toEqual(['src/日本語.ts']);
    expect(ids(index.query('with spaces', { kinds: ['file'] }))).toEqual(['notes with spaces.txt']);
    expect(ids(index.query('dash', { kinds: ['file'] }))).toEqual(['-dash.txt']);
    expect(ids(index.query('branch', { kinds: ['command'] }))).toEqual(
      expect.arrayContaining(['branch.create', 'branch.delete']),
    );
    const hit = index.query('guide', { kinds: ['file'] })[0];
    expect(hit?.repo).toBe(s.session.id);
    expect(hit?.ranges).toEqual([[5, 10]]);
    expect(index.sizeOf('file')).toBe(7);
  });

  it('follows real commands: branches appear and disappear, undo included', async () => {
    const s = await open(base);
    const index = indexFor(s);
    await index.rebuild(s.session);
    expect(index.query('hotfix', { kinds: ['branch'] })).toEqual([]);
    const created = await s.services.branch.create(s.session, 'hotfix/urgent');
    expect(created.ok).toBe(true);
    await waitFor(
      () => index.query('hotfix', { kinds: ['branch'] }).length === 1,
      'branch to appear',
    );
    const undone = await s.undo();
    expect(undone.ok).toBe(true);
    await waitFor(
      () => index.query('hotfix', { kinds: ['branch'] }).length === 0,
      'branch to vanish',
    );
    const tag = await s.services.tag.create(s.session, 'v3');
    expect(tag.ok).toBe(true);
    await waitFor(() => index.query('v3', { kinds: ['tag'] }).length === 1, 'tag to appear');
  });

  it('picks up files of a new commit and marks the new current branch', async () => {
    const s = await open(base);
    const index = indexFor(s);
    await index.rebuild(s.session);
    await writeFile(join(s.repo.path, 'src', 'fresh.ts'), 'y\n');
    expect((await s.services.staging.stage(s.session, ['src/fresh.ts'])).ok).toBe(true);
    const c = await s.services.commit.commit(s.session, { message: 'Add fresh' });
    expect(c.ok).toBe(true);
    await waitFor(
      () => index.query('fresh.ts', { kinds: ['file'] }).length === 1,
      'file to appear',
    );
    const co = await s.services.branch.checkout(s.session, 'topic', { policy: 'refuse' });
    expect(co.ok).toBe(true);
    await waitFor(
      () => index.query('topic', { kinds: ['branch'] })[0]?.detail === 'current',
      'topic to become current',
    );
  });

  it('leaves out the entries of other repositories and of forgotten ones', async () => {
    const s = await open(base);
    const index = indexFor(s);
    await index.rebuild(s.session);
    expect(index.query('topic', { repo: s.session.id, kinds: ['branch'] })).toHaveLength(1);
    expect(index.query('topic', { repo: 'other-repo' as never, kinds: ['branch'] })).toEqual([]);
    // Commands are not tied to a repository and stay visible in any context.
    expect(
      index.query('branch', { repo: 'other-repo' as never, kinds: ['command'] }).length,
    ).toBeGreaterThan(0);
    index.forget(s.session.id);
    expect(index.query('topic', { kinds: ['branch'] })).toEqual([]);
  });

  it('indexes an empty repository (unborn HEAD) without files or branches', async () => {
    const s = await open((b) => b);
    const index = indexFor(s);
    const r = await index.rebuild(s.session);
    expect(r.ok && r.value.failures).toEqual([]);
    expect(index.sizeOf('file')).toBe(0);
    expect(index.sizeOf('branch')).toBe(0);
  });

  it('indexes 100 000 paths and answers queries quickly', async () => {
    const paths: string[] = [];
    const dirs = [
      'src',
      'lib',
      'packages/core',
      'packages/ui',
      'docs/guide',
      'test/unit',
      'test/e2e',
    ];
    for (let i = 0; paths.length < 100_000; i++) {
      const d = dirs[i % dirs.length] ?? 'src';
      paths.push(
        `${d}/module-${String(i % 997)}/component${String(i)}.${i % 3 === 0 ? 'ts' : 'tsx'}`,
      );
    }
    const index = new SearchIndex();
    indexes.push(index);
    index.register(
      new FakeProvider({
        name: 'files',
        kind: 'file',
        entries: paths.map((p) => entry('file', p)),
      }),
    );
    await index.whenIdle();
    expect(index.size).toBe(100_000);
    const queries = ['comp1234', 'pkgui', 'src', 'tsx', 'e2e c99', 'zzzz', 'a'];
    for (const q of queries) {
      const t0 = performance.now();
      const hits = index.query(q, { limit: 50 });
      const ms = performance.now() - t0;
      // Only guards against algorithmic blow-ups (coverage and parallel runs slow this down a lot);
      // the bench measures the real numbers.
      expect(ms, `query ${q}`).toBeLessThan(10_000);
      expect(hits.length).toBeLessThanOrEqual(50);
    }
    expect(ids(index.query('component99999', { limit: 1 }))).toEqual([
      expect.stringMatching(/component99999\./),
    ]);
  });
});

describe('AuthorIndex on a real repository', () => {
  const authors = (b: ReturnType<typeof RepoFixture.in>) =>
    b
      .commit('a1', {
        files: { 'a.txt': '1\n' },
        author: { name: 'Ann Smith', email: 'ann@example.com' },
      })
      .commit('a2', {
        files: { 'a.txt': '2\n' },
        author: { name: 'ann smith', email: 'ANN@Example.com' },
      })
      .commit('a3', {
        files: { 'a.txt': '3\n' },
        author: { name: 'Ann Smith', email: 'asmith@work.example' },
      })
      .commit('b1', {
        files: { 'b.txt': '1\n' },
        author: { name: 'Bob Plus', email: 'bob+git@example.com' },
      })
      .commit('c1', {
        files: { 'c.txt': '1\n' },
        author: { name: 'Cy', email: 'cy@example.com' },
      })
      .commit('h1', {
        files: { 'h.txt': '1\n' },
        author: { name: 'Hat Caret', email: 'h^at.x@example.com' },
      })
      .branch('side', { at: 'a1', checkout: true })
      .commit('s1', {
        files: { 's.txt': '1\n' },
        author: { name: 'Dee', email: 'dee@example.com' },
      })
      .checkout('main');

  it('groups authors across all branches, case-insensitively and by name', async () => {
    const s = await open(authors);
    const index = new AuthorIndex();
    const r = await index.refresh(s.session);
    expect(r.ok).toBe(true);
    const groups = index.groups(s.session);
    expect(groups.map((g) => [g.name, g.commits])).toEqual([
      ['Ann Smith', 3],
      ['Bob Plus', 1],
      ['Cy', 1],
      ['Dee', 1],
      ['Hat Caret', 1],
    ]);
    expect(groups[0]?.emails).toEqual(['ann@example.com', 'asmith@work.example']);
    expect(index.truncated(s.session)).toBe(false);
  });

  it('produces patterns that git matches as written, for graph filters and commit search', async () => {
    const s = await open(authors);
    const index = new AuthorIndex();
    await index.refresh(s.session);
    const search = new CommitSearchService();
    for (const [name, expected] of [
      ['Ann Smith', ['a1', 'a2', 'a3']],
      ['Bob Plus', ['b1']],
      ['Dee', ['s1']],
      ['Hat Caret', ['h1']],
    ] as const) {
      const g = index.groups(s.session).find((x) => x.name === name);
      expect(g).toBeDefined();
      const page = await search.search(s.session, { authors: g?.filter ?? [], refs: 'all' });
      expect(page.ok && page.value.items.map((c) => c.subject).sort()).toEqual([...expected]);
    }
    // A team is the union.
    const team = new AuthorIndex({
      teams: () => [{ id: 't', name: 'T', members: ['Cy', 'DEE@example.com'] }],
    });
    await team.refresh(s.session);
    const t = team.teams(s.session)[0];
    const page = await search.search(s.session, { authors: t?.filter ?? [], refs: 'all' });
    expect(page.ok && page.value.items.map((c) => c.subject).sort()).toEqual(['c1', 's1']);
  });

  it('follows new commits when attached', async () => {
    const s = await open(authors);
    const index = new AuthorIndex();
    index.attach(s.session);
    await index.refresh(s.session);
    expect(index.groups(s.session)).toHaveLength(5);
    await s.repo.git(['config', 'user.name', 'Newcomer']);
    await s.repo.git(['config', 'user.email', 'new@example.com']);
    await writeFile(join(s.repo.path, 'n.txt'), 'n\n');
    expect((await s.services.staging.stage(s.session, ['n.txt'])).ok).toBe(true);
    expect((await s.services.commit.commit(s.session, { message: 'n' })).ok).toBe(true);
    await waitFor(() => index.groups(s.session).length === 6, 'the new author');
  });
});
