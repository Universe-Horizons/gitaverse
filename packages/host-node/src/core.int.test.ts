/**
 * `createCore` against real git, real files and real watchers: the end-to-end flows of the api
 * package (M-19) rerun through the CLI engines, every method once with an offline check, the
 * write engine composition, persistence and a shutdown that kills a hung git child.
 */
import { chmod, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { MessageChannel } from 'node:worker_threads';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import {
  ApiClient,
  MessagePortTransport,
  graphRowsFromDto,
  readMethodNames,
} from '@git-averse/api';
import type { ApiEvents } from '@git-averse/api';
import { unsafeRefName } from '@git-averse/domain';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  scenarioNames,
  scenarios,
  withExternalGit,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';
import { FakeHttpClient, eventually } from '@git-averse/testing';

import {
  bootRealCore,
  gitPathOf,
  isolatedNodeEnv,
  must,
  mustErr,
  type RecordingSink,
} from './__fixtures__/helpers.js';
import { createCore, type Core } from './core.js';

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

async function repoOf(b: { build(): Promise<Repo> }): Promise<Repo> {
  const repo = await b.build();
  cleanup.push(() => repo.dispose());
  return repo;
}

async function boot(
  extra: Parameters<typeof bootRealCore>[1] = {},
): Promise<{ core: Core; appDataDir: string; sink: RecordingSink }> {
  const booted = await bootRealCore(iso, extra);
  cleanup.push(async () => {
    await booted.core.dispose();
    await rm(booted.appDataDir, { recursive: true, force: true });
  });
  return booted;
}

const transports = {
  'in-process': (core: Core): ApiClient => core.client,
  'message-port': (core: Core): ApiClient => {
    const channel = new MessageChannel();
    core.server.attach(new MessagePortTransport(channel.port1));
    const client = new ApiClient(new MessagePortTransport(channel.port2));
    cleanup.push(() => {
      client.dispose();
      channel.port2.close();
      return Promise.resolve();
    });
    return client;
  },
} as const;

describe.each(Object.keys(transports) as (keyof typeof transports)[])(
  'flows through createCore over %s',
  (kind) => {
    it('repos.open → graph → write a file → repo.changed → status, blob, diff, history', async () => {
      const repo = await repoOf(
        scenarios
          .basic(RepoFixture.in(iso))
          .commit('u', { files: { 'dir with space/ñ ü.txt': 'unicode\r\nline\r\n' } }),
      );
      const { core } = await boot();
      const client = transports[kind](core);

      const opened = must(await client.call('repos.open', { path: repo.path }));
      expect(opened.info.worktree).toBe(repo.path);
      const handle = must(
        await client.call('graph.open', { repoId: opened.repoId, order: 'topo' }),
      );
      expect(handle.complete).toBe(true);
      const rows = must(await client.call('graph.rows', { handle: handle.id, from: 0, to: 50 }));
      expect(rows.lanes).toBeInstanceOf(Uint32Array);
      const decoded = graphRowsFromDto(rows);
      const real = decoded.filter((r) => r.synthetic === undefined);
      expect(real[0]?.oid).toBe(repo.oid('u'));
      expect(real[0]?.labels.map((l) => l.name)).toContain('main');
      expect(real.some((r) => r.labels.some((l) => l.name === 'feature'))).toBe(true);

      const clean = must(await client.call('status.get', { repoId: opened.repoId }));
      expect(clean.entries).toEqual([]);

      const changed: ApiEvents['repo.changed'][] = [];
      client.on('repo.changed', (e) => changed.push(e));
      // Let the watchers settle before the change they should report.
      await new Promise((r) => setTimeout(r, 300));
      await repo.writeFile('dir with space/ñ ü.txt', 'changed\r\n');
      await repo.writeFile('brand new.txt', 'new\n');
      await eventually(() => changed.some((e) => e.areas.includes('worktree')), {
        timeoutMs: 15_000,
      });
      expect(changed[0]?.repoId).toBe(opened.repoId);

      const dirty = must(await client.call('status.get', { repoId: opened.repoId }));
      expect(dirty.entries.map((e) => [e.path, e.index, e.worktree])).toEqual([
        ['dir with space/ñ ü.txt', '.', 'M'],
        ['brand new.txt', '?', '?'],
      ]);
      const blob = must(
        await client.call('blob.read', {
          repoId: opened.repoId,
          rev: 'HEAD',
          path: 'dir with space/ñ ü.txt',
        }),
      );
      expect(blob.text).toMatchObject({ content: 'unicode\r\nline\r\n', eol: 'crlf' });
      const file = must(
        await client.call('diff.file', {
          repoId: opened.repoId,
          spec: { kind: 'worktree' },
          path: 'dir with space/ñ ü.txt',
        }),
      );
      expect(file.hunks.length).toBeGreaterThan(0);
      const history = must(
        await client.call('history.file', {
          repoId: opened.repoId,
          path: 'dir with space/ñ ü.txt',
        }),
      );
      expect(history.items.map((h) => h.commit.oid)).toEqual([repo.oid('u')]);
    });

    it('graph.replaced after an external commit; the old handle keeps answering', async () => {
      const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
      const { core } = await boot();
      const client = transports[kind](core);
      const opened = must(await client.call('repos.open', { path: repo.path }));
      const handle = must(await client.call('graph.open', { repoId: opened.repoId }));
      must(await client.call('graph.rows', { handle: handle.id, from: 0, to: 10 }));
      const replaced: ApiEvents['graph.replaced'][] = [];
      client.on('graph.replaced', (e) => replaced.push(e));
      await new Promise((r) => setTimeout(r, 300));

      await withExternalGit(repo, async (git) => {
        await git(['commit', '--allow-empty', '-m', 'external commit']);
      });
      await eventually(() => replaced.length > 0, { timeoutMs: 15_000 });

      const event = replaced[0];
      expect(event).toMatchObject({ repoId: opened.repoId, old: handle.id });
      if (event === undefined) return;
      const top = graphRowsFromDto(
        must(await client.call('graph.rows', { handle: event.new.id, from: 0, to: 2 })),
      ).filter((r) => r.synthetic === undefined);
      expect(top[0]?.subject).toBe('external commit');
      const old = must(await client.call('graph.rows', { handle: handle.id, from: 0, to: 1 }));
      expect(old.count).toBe(1);
    });

    it('concurrent requests with one cancelled; the connection stays healthy', async () => {
      const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
      const { core } = await boot();
      const client = transports[kind](core);
      const { repoId } = must(await client.call('repos.open', { path: repo.path }));
      const controller = new AbortController();
      const calls = [
        client.call('refs.list', { repoId }),
        client.call('status.get', { repoId }),
        client.call(
          'commits.search',
          { repoId, query: { refs: 'all' } },
          { signal: controller.signal },
        ),
        client.call('graph.open', { repoId }),
        client.call('diff.summary', { repoId, spec: { kind: 'commit', oid: repo.oid('c') } }),
        client.call('commit.details', { repoId, oid: repo.oid('b') }),
      ];
      controller.abort();
      const [refs, status, cancelled, graph, diff, details] = await Promise.all(calls);
      expect(cancelled).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
      for (const r of [refs, status, graph, diff, details]) expect(r?.ok).toBe(true);
      expect(must(await client.call('repos.list', {})).repos).toHaveLength(1);
    });
  },
);

describe('the whole API against real repositories', () => {
  it.each(scenarioNames.filter((n) => n !== 'hooks-reject'))(
    'scenario %s: open, graph, refs, status, close',
    async (name) => {
      const repo = await repoOf(scenarios[name](RepoFixture.in(iso)));
      const { core } = await boot();
      const { client } = core;
      const opened = must(await client.call('repos.open', { path: repo.path }));
      const handle = must(await client.call('graph.open', { repoId: opened.repoId }));
      if (handle.total > 0) {
        const rows = must(
          await client.call('graph.rows', {
            handle: handle.id,
            from: 0,
            to: Math.min(handle.total, 100),
          }),
        );
        expect(rows.count).toBeGreaterThan(0);
      }
      must(await client.call('refs.list', { repoId: opened.repoId }));
      if (!opened.info.isBare) must(await client.call('status.get', { repoId: opened.repoId }));
      must(await client.call('repos.close', { repoId: opened.repoId }));
      expect(must(await client.call('repos.list', {})).repos).toEqual([]);
    },
  );

  it('every read method once; no HTTP request is made (offline suite)', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
    const http = new FakeHttpClient();
    const { core } = await boot({ overrides: { http } });
    const { client } = core;
    const called = new Set<string>();
    const call: ApiClient['call'] = (method, params, o) => {
      called.add(method);
      return client.call(method, params, o);
    };
    must(await call('app.version', {}));
    must(await call('app.doctor', {}));
    const { repoId } = must(await call('repos.open', { path: repo.path }));
    must(await call('repos.list', {}));
    const handle = must(await call('graph.open', { repoId, initialLimit: 1 }));
    must(await call('graph.rows', { handle: handle.id, from: 0, to: 10 }));
    must(await call('graph.loadMore', { handle: handle.id, count: 'all' }));
    const next = must(
      await call('graph.setFilters', { handle: handle.id, filters: { hideTags: true } }),
    );
    must(await call('graph.close', { handle: next.id }));
    const refs = must(await call('refs.list', { repoId }));
    must(await call('refs.enrich', { repoId, refs: refs.local.map((r) => r.name) }));
    must(await call('status.get', { repoId }));
    const c = repo.oid('c');
    must(await call('diff.summary', { repoId, spec: { kind: 'commit', oid: c } }));
    must(
      await call('diff.file', {
        repoId,
        spec: { kind: 'commit', oid: c },
        path: 'docs/guide.md',
      }),
    );
    must(await call('diff.combinedSummary', { repoId, oids: [c], includeWip: true }));
    const details = must(await call('commit.details', { repoId, oid: c }));
    must(await call('commits.search', { repoId, query: { text: 'c' } }));
    must(await call('history.file', { repoId, path: 'README.md' }));
    must(await call('blob.read', { repoId, rev: 'HEAD', path: 'README.md' }));
    must(await call('blob.info', { repoId, rev: 'HEAD', path: 'README.md' }));
    must(await call('config.list', { repoId }));
    must(await call('config.list', {}));
    must(
      await call('avatars.resolve', {
        identities: [{ name: details.commit.author.name, email: details.commit.author.email }],
      }),
    );
    must(await call('appstate.set', { key: 'recents', op: 'touch', path: repo.path }));
    must(await call('appstate.get', { key: 'recents' }));
    must(await call('repos.close', { repoId }));
    expect(called).toEqual(new Set([...readMethodNames, 'appstate.set', 'appstate.get']));
    expect(http.requests).toEqual([]);
  });

  it('opening a subdirectory returns the session of its repository', async () => {
    const repo = await repoOf(
      scenarios.basic(RepoFixture.in(iso)).commit('d', { files: { 'a b/c d/e.txt': 'x\n' } }),
    );
    const { core } = await boot();
    const first = must(await core.client.call('repos.open', { path: repo.path }));
    const second = must(
      await core.client.call('repos.open', { path: join(repo.path, 'a b', 'c d') }),
    );
    expect(second.repoId).toBe(first.repoId);
    expect(must(await core.client.call('repos.list', {})).repos).toHaveLength(1);
  });

  it('errors are values: not a repository, missing path, bad ids', async () => {
    const plain = await mkdtemp(join(tmpdir(), 'ga-plain-'));
    cleanup.push(() => rm(plain, { recursive: true, force: true }));
    const { core } = await boot();
    const { client } = core;
    expect(mustErr(await client.call('repos.open', { path: plain })).code).toBe('NotARepository');
    expect(mustErr(await client.call('repos.open', { path: join(plain, 'missing') })).code).toBe(
      'NotFound',
    );
    expect(mustErr(await client.call('status.get', { repoId: 'nope' })).code).toMatch(
      /NotFound|InvalidArgument|PreconditionFailed/,
    );
  });
});

describe('composition', () => {
  it('each session has the write ports: a branch created through its engine shows in refs.list', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
    const { core } = await boot();
    const { repoId } = must(await core.client.call('repos.open', { path: repo.path }));
    const session = core.deps.registry.get(repoId as never);
    expect(session?.engine.branch).toBeDefined();
    if (session?.engine.branch === undefined) return;
    const created = await session.engine.branch.create(session.info, {
      name: unsafeRefName('refs/heads/made-by-core'),
    });
    expect(created.ok).toBe(true);
    const refs = must(await core.client.call('refs.list', { repoId }));
    expect(refs.local.map((r) => r.name)).toContain('refs/heads/made-by-core');
  });

  it('app state survives a restart on the same app data directory', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
    const dir = await mkdtemp(join(tmpdir(), 'ga-persist-'));
    cleanup.push(() => rm(dir, { recursive: true, force: true }));
    const first = await bootRealCore(iso, { appDataDir: dir });
    must(
      await first.core.client.call('appstate.set', {
        key: 'recents',
        op: 'touch',
        path: repo.path,
        alias: 'my repo',
      }),
    );
    await first.core.dispose();
    const second = await bootRealCore(iso, { appDataDir: dir });
    cleanup.push(() => second.core.dispose());
    const got = must(await second.core.client.call('appstate.get', { key: 'recents' }));
    expect(got).toMatchObject({ key: 'recents', value: [{ path: repo.path, alias: 'my repo' }] });
  });

  it('the app data directory defaults to the environment (isolated XDG directory)', async () => {
    const created = must(
      await createCore({
        env: isolatedNodeEnv(iso),
        ...gitPathOf(iso),
        sinks: [],
      }),
    );
    cleanup.push(() => created.dispose());
    const doctor = must(await created.client.call('app.doctor', {}));
    const dir = doctor.checks.find((c) => c.id === 'appData')?.details?.['path'];
    expect(dir).toBe(isolatedNodeEnv(iso).appDataDir);
    expect(dir).toMatch(/git-averse$/);
  });

  it('GitNotFound for a git path that does not exist', async () => {
    const e = mustErr(
      await createCore({
        env: isolatedNodeEnv(iso),
        gitPath: join(tmpdir(), 'definitely', 'not', 'git'),
        sinks: [],
      }),
    );
    expect(e.code).toBe('GitNotFound');
  });

  it('dispose closes the repositories and the client afterwards fails cleanly', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
    const { core, sink } = await boot();
    must(await core.client.call('repos.open', { path: repo.path }));
    expect(core.deps.registry.list()).toHaveLength(1);
    await core.dispose();
    expect(core.deps.registry.list()).toEqual([]);
    expect(sink.steps()).toEqual(['server', 'registry', 'pools', 'scheduler', 'services', 'sinks']);
    expect((await core.client.call('repos.list', {})).ok).toBe(false);
    await core.dispose();
  });
});

describe.skipIf(process.platform === 'win32')('shutdown with a hung git child', () => {
  async function hangingGit(): Promise<{ script: string; pidFile: string }> {
    const dir = await mkdtemp(join(tmpdir(), 'ga-hang-'));
    cleanup.push(() => rm(dir, { recursive: true, force: true }));
    const script = join(dir, 'git');
    const pidFile = join(dir, 'pid');
    await mkdir(dir, { recursive: true });
    await writeFile(
      script,
      `#!/bin/sh\nif [ "$1" = "--version" ]; then exec "${iso.git}" --version; fi\necho $$ > "${pidFile}"\nexec sleep 600\n`,
    );
    await chmod(script, 0o755);
    return { script, pidFile };
  }

  function alive(pid: number): boolean {
    try {
      process.kill(pid, 0);
      return true;
    } catch {
      return false;
    }
  }

  it('dispose cancels the request, kills the child and returns promptly', async () => {
    const { readFile } = await import('node:fs/promises');
    const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
    const { script, pidFile } = await hangingGit();
    const { core } = await boot({ gitPath: script });
    const pending = core.client.call('repos.open', { path: repo.path });
    let pid = 0;
    await eventually(
      async () => {
        try {
          pid = Number((await readFile(pidFile, 'utf8')).trim());
        } catch {
          return false;
        }
        return Number.isInteger(pid) && pid > 0;
      },
      { timeoutMs: 15_000 },
    );
    expect(alive(pid)).toBe(true);
    const started = Date.now();
    await core.dispose();
    expect(Date.now() - started).toBeLessThan(core.limits.shutdownGraceMs);
    await eventually(() => !alive(pid), { timeoutMs: 10_000 });
    const answer = await pending;
    expect(answer.ok).toBe(false);
    expect(core.deps.scheduler.stats.running).toBe(0);
  });
});
