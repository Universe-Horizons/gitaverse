/**
 * End-to-end (Round 2, 0.6 and 1.0): the productivity and maintenance features through
 * `createCore`, over both transports, on real repositories and the real file system: blame,
 * search, settings and profiles (persisted across a restart of the core), workspaces and WIP,
 * working files inside the worktree (and refusal outside), the integrated terminal on a real pty
 * (skipped when node-pty cannot spawn here), maintenance and the diagnostics bundle.
 */
import { existsSync } from 'node:fs';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type Repo,
  type RepoFixtureBuilder,
} from '@git-averse/git-fixtures';
import { eventually } from '@git-averse/testing';

import {
  bootFeatureCore,
  codeOf,
  ok,
  transportKinds,
  type FeatureCore,
  type TransportKind,
} from '../__fixtures__/features.js';
import type { HostEvents } from '../methods.js';

let iso: IsolatedGitEnv;
const cleanup: (() => Promise<void>)[] = [];

beforeAll(async () => {
  iso = await makeIsolatedGitEnv();
});
afterEach(async () => {
  for (const fn of cleanup.splice(0).reverse()) await fn();
});
afterAll(async () => {
  await iso.dispose();
});

const dec = new TextDecoder();
const ada = { name: 'Ada Lovelace', email: 'ada@example.com' };
const bob = { name: 'Bob Builder', email: 'bob@example.com' };

/** a.txt by Ada, line 2 rewritten by Bob; a branch and a tag for search. */
const history = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  b
    .commit('first', {
      files: { 'a.txt': 'one\ntwo\nthree\n', 'README.md': 'readme\n' },
      author: ada,
    })
    .commit('second', { files: { 'a.txt': 'one\nTWO\nthree\n' }, author: bob })
    .branch('feature/login')
    .tag('v1.0');

/** The terminal's shell: `/bin/sh` on POSIX (hermetic), the environment's choice on Windows. */
const shell =
  process.platform === 'win32' ? {} : { features: { shell: { executable: '/bin/sh' } } };

interface Setup {
  readonly f: FeatureCore;
  readonly repo: Repo;
  readonly repoId: string;
  git(args: readonly string[], cwd?: string): Promise<string>;
}

async function setup(
  kind: TransportKind,
  o: { events?: readonly (keyof HostEvents)[]; appDataDir?: string; keepAppData?: boolean } = {},
): Promise<Setup> {
  const repo = await history(RepoFixture.in(iso)).build();
  cleanup.push(() => repo.dispose());
  const f = await bootFeatureCore(iso, kind, {
    events: o.events ?? [],
    extra: { ...shell, ...(o.appDataDir === undefined ? {} : { appDataDir: o.appDataDir }) },
    keepAppData: o.keepAppData ?? false,
  });
  cleanup.push(() => f.dispose());
  return {
    f,
    repo,
    repoId: await f.open(repo.path),
    git: async (args, cwd) =>
      dec.decode((await repo.git(args, cwd === undefined ? {} : { cwd })).stdout).trim(),
  };
}

describe.each(transportKinds)('productivity through createCore over %s', (kind) => {
  it('blame attributes every line to its commit and author (cached second call agrees)', async () => {
    const s = await setup(kind);
    const res = ok(
      await s.f.client.call('blame.file', { repoId: s.repoId, rev: 'HEAD', path: 'a.txt' }),
    );
    expect(res).toMatchObject({ lineCount: 3, truncated: false });
    const byLine = new Map(
      res.hunks.flatMap((h) =>
        Array.from({ length: h.lineCount }, (_, i) => [h.finalStart + i, h] as const),
      ),
    );
    expect(byLine.get(1)?.author).toMatchObject(ada);
    expect(byLine.get(2)?.author).toMatchObject(bob);
    expect(byLine.get(2)).toMatchObject({ oid: s.repo.oid('second'), summary: 'second' });
    expect(res.hunks.flatMap((h) => h.lines ?? [])).toEqual(['one', 'TWO', 'three']);
    const again = ok(
      await s.f.client.call('blame.file', { repoId: s.repoId, rev: 'HEAD', path: 'a.txt' }),
    );
    expect(again).toEqual(res);
    expect(
      codeOf(
        await s.f.client.call('blame.file', { repoId: s.repoId, rev: 'HEAD', path: 'nope.txt' }),
      ),
    ).toBe('NotFound');
  });

  it('search finds branches, tags, files and commands, and follows a new branch', async () => {
    const s = await setup(kind);
    ok(await s.f.client.call('search.rebuild', { repoId: s.repoId }));
    const q = async (text: string, kinds?: ('branch' | 'tag' | 'file' | 'repo' | 'command')[]) =>
      ok(
        await s.f.client.call('search.query', {
          text,
          repoId: s.repoId,
          ...(kinds === undefined ? {} : { kinds }),
        }),
      ).hits;
    expect((await q('login', ['branch'])).map((h) => h.id)).toEqual(['refs/heads/feature/login']);
    expect((await q('v1', ['tag'])).map((h) => h.label)).toEqual(['v1.0']);
    expect((await q('readme', ['file'])).map((h) => h.id)).toEqual(['README.md']);
    // The command palette lists the commands registered in the core (local and Round 2 kinds).
    expect((await q('cherry', ['command'])).length).toBeGreaterThan(0);

    // The real watcher refreshes the session; a rebuild then finds the new branch.
    await s.git(['branch', 'hotfix/urgent']);
    await eventually(async () => {
      ok(await s.f.client.call('search.rebuild', { repoId: s.repoId }));
      return (await q('urgent', ['branch'])).some((h) => h.label === 'hotfix/urgent');
    });
  });

  it('settings and profiles round-trip and survive a restart of the core', async () => {
    const appDataDir = await mkdtemp(join(tmpdir(), 'ga-e2e-settings-'));
    cleanup.push(() => rm(appDataDir, { recursive: true, force: true }));
    const first = await setup(kind, {
      appDataDir,
      keepAppData: true,
      events: ['settings.changed', 'profile.changed'],
    });
    const c1 = first.f.client;
    ok(await c1.call('settings.set', { key: 'ui.notificationPosition', value: 'top-left' }));
    expect(ok(await c1.call('settings.get', { key: 'ui.notificationPosition' }))).toMatchObject({
      value: 'top-left',
      origin: 'app',
    });
    expect(
      codeOf(await c1.call('settings.set', { key: 'ui.notificationPosition', value: 42 })),
    ).toBe('InvalidArgument');
    const work = ok(
      await c1.call('profiles.create', {
        name: 'Work',
        identity: { name: 'Ada at Work', email: 'ada@work.example' },
      }),
    );
    ok(await c1.call('profiles.switch', { id: work.id }));
    expect(ok(await c1.call('profiles.list', {})).activeId).toBe(work.id);
    await eventually(() => first.f.events.some((e) => e.name === 'profile.changed'));
    await first.f.dispose();

    // A new core on the same app data directory reads both back.
    const second = await setup(kind, { appDataDir, keepAppData: true });
    const c2 = second.f.client;
    expect(ok(await c2.call('settings.get', { key: 'ui.notificationPosition' })).value).toBe(
      'top-left',
    );
    const listed = ok(await c2.call('profiles.list', {}));
    expect(listed.activeId).toBe(work.id);
    expect(listed.profiles.find((p) => p.id === work.id)?.identity).toEqual({
      name: 'Ada at Work',
      email: 'ada@work.example',
    });
    ok(await c2.call('settings.reset', { key: 'ui.notificationPosition' }));
    expect(ok(await c2.call('settings.get', { key: 'ui.notificationPosition' })).origin).toBe(
      'default',
    );
  });

  it('workspaces group repositories and report their work in progress', async () => {
    const s = await setup(kind);
    const other = await RepoFixture.in(iso)
      .commit('o', { files: { 'o.txt': 'o\n' } })
      .build();
    cleanup.push(() => other.dispose());
    const ws = ok(await s.f.client.call('workspaces.create', { name: 'Team' }));
    for (const p of [s.repo.path, other.path]) {
      ok(await s.f.client.call('workspaces.addRepo', { workspaceId: ws.id, path: p }));
    }
    const got = ok(await s.f.client.call('workspaces.get', { id: ws.id }));
    expect(got.repos.map((r) => r.path).sort()).toEqual([s.repo.path, other.path].sort());
    expect(ok(await s.f.client.call('wip.repos', { workspaceId: ws.id })).repos).toEqual([]);

    await writeFile(join(other.path, 'new.txt'), 'untracked\n');
    const wip = ok(await s.f.client.call('wip.repos', { workspaceId: ws.id }));
    expect(wip.examined).toBe(2);
    expect(wip.repos).toHaveLength(1);
    expect(wip.repos[0]).toMatchObject({ path: other.path, untracked: 1, dirty: true });
    expect(
      ok(await s.f.client.call('workspaces.list', {})).workspaces.map((w) => w.name),
    ).toContain('Team');
  });

  it('working files: read and write inside the worktree (undoable), refusal outside', async () => {
    const s = await setup(kind);
    const read = ok(await s.f.client.call('files.read', { repoId: s.repoId, path: 'a.txt' }));
    expect(read).toMatchObject({ content: 'one\nTWO\nthree\n', eol: 'lf', binary: false });
    const w = ok(
      await s.f.client.call('files.write', {
        repoId: s.repoId,
        path: 'a.txt',
        content: 'one\nTWO\nthree\nfour\n',
        encoding: 'utf-8',
        eol: 'lf',
        stage: true,
        expected: read.version,
      }),
    );
    expect(w.value).toMatchObject({ changed: true, staged: true });
    expect(await s.git(['status', '--porcelain'])).toBe('M  a.txt');
    ok(await s.f.client.call('undo.undo', { repoId: s.repoId }));
    expect(await readFile(join(s.repo.path, 'a.txt'), 'utf8')).toBe('one\nTWO\nthree\n');
    expect(await s.git(['status', '--porcelain'])).toBe('');

    const outside = join(s.repo.path, '..', 'outside-e2e.txt');
    for (const path of ['../outside-e2e.txt', outside, '.git/config', 'sub/../../x']) {
      const res = await s.f.client.call('files.write', {
        repoId: s.repoId,
        path,
        content: 'x',
        encoding: 'utf-8',
        eol: 'lf',
      });
      expect(codeOf(res), path).toBe('InvalidArgument');
      expect(codeOf(await s.f.client.call('files.read', { repoId: s.repoId, path })), path).toBe(
        'InvalidArgument',
      );
    }
    expect(existsSync(outside)).toBe(false);
  });

  it('terminal: open a real pty, run a command, resize, close (skipped without node-pty)', async (ctx) => {
    const s = await setup(kind, {
      events: ['terminal.opened', 'terminal.data', 'terminal.resized', 'terminal.closed'],
    });
    const opened = await s.f.client.call('terminal.open', { repoId: s.repoId, cols: 80, rows: 24 });
    if (!opened.ok) {
      // node-pty has no prebuilt binary for this platform or cannot spawn here.
      ctx.skip(`pty unavailable: ${opened.error.code} ${opened.error.message.fallback}`);
      return;
    }
    const t = opened.value;
    expect(t.info).toMatchObject({ worktree: s.repo.path, state: 'running' });
    const output = (): string =>
      s.f.events
        .filter((e) => e.name === 'terminal.data')
        .map((e) => dec.decode((e.payload as { data: Uint8Array }).data))
        .join('');
    ok(
      await s.f.client.call('terminal.write', {
        id: t.id,
        data: 'printf \'e2e-%s\\n\' $(basename "$PWD")\r',
      }),
    );
    const dirName = s.repo.path.split(/[\\/]/).at(-1) ?? '';
    await eventually(() => output().includes(`e2e-${dirName}`), { timeoutMs: 10_000 });

    ok(await s.f.client.call('terminal.resize', { id: t.id, cols: 120, rows: 40 }));
    await eventually(() => s.f.events.some((e) => e.name === 'terminal.resized'));
    expect(ok(await s.f.client.call('terminal.list', { repoId: s.repoId })).terminals).toHaveLength(
      1,
    );

    ok(await s.f.client.call('terminal.close', { id: t.id }));
    await eventually(() => s.f.events.some((e) => e.name === 'terminal.closed'));
    expect(ok(await s.f.client.call('terminal.list', { repoId: s.repoId })).terminals).toEqual([]);
  });

  it('maintenance runs gc and commit-graph; diagnostics export a redacted bundle', async () => {
    const s = await setup(kind);
    const caps = ok(await s.f.client.call('maintenance.capabilities', { repoId: s.repoId }));
    expect(caps.supported).toEqual(expect.arrayContaining(['gc', 'commit-graph']));
    const run = ok(
      await s.f.client.call('maintenance.run', {
        repoId: s.repoId,
        tasks: ['gc', 'commit-graph'],
        gc: { prune: 'now' },
      }),
    );
    expect(run.report.status).toBe('ok');
    expect(run.report.tasks.map((t) => [t.task, t.status])).toEqual([
      ['gc', 'done'],
      ['commit-graph', 'done'],
    ]);
    expect(
      existsSync(join(s.repo.gitDir, 'objects', 'info', 'commit-graph')) ||
        existsSync(join(s.repo.gitDir, 'objects', 'info', 'commit-graphs')),
    ).toBe(true);
    // The repository still reads after its pools were stopped for gc.
    expect(JSON.stringify(ok(await s.f.client.call('refs.list', { repoId: s.repoId })))).toContain(
      'refs/heads/feature/login',
    );
    expect(
      codeOf(
        await s.f.client.call('maintenance.run', {
          repoId: s.repoId,
          tasks: ['gc'],
          gc: { prune: '--now' },
        }),
      ),
    ).toBe('InvalidArgument');

    const diag = ok(await s.f.client.call('diagnostics.export', {}));
    const bundle = JSON.parse(diag.json) as {
      schema: unknown;
      app: Record<string, unknown>;
      repositories: unknown[];
    };
    expect(bundle.app).toMatchObject({ name: 'git-averse' });
    expect(bundle.repositories).toHaveLength(1);
    expect(diag.json).not.toContain(iso.home);
  });
});
