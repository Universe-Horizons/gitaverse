/**
 * The developer CLI against real repositories: in process through `runCli`, and as a real
 * process (`bin.ts` under tsx) for exit codes, streams and signals.
 */
import { spawn } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { schemas, graphRowsFromDto } from '@git-averse/api';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  scenarios,
  skipUnlessGit,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';
import { eventually } from '@git-averse/testing';

import { gitPathOf, isolatedNodeEnv } from '../__fixtures__/helpers.js';

import { exitCodes, runCli } from './run.js';
import { startCoreWorker } from './serve.js';

const root = fileURLToPath(new URL('../../../../', import.meta.url));
const binFile = fileURLToPath(new URL('../bin.ts', import.meta.url));
// An absolute loader URL: `--import tsx` would resolve from the child's working directory.
const tsxLoader = pathToFileURL(join(root, 'node_modules', 'tsx', 'dist', 'loader.mjs')).href;
const tsxArgs = ['--conditions=@git-averse/source', '--import', tsxLoader] as const;

let iso: IsolatedGitEnv;
const cleanup: (() => Promise<void>)[] = [];

beforeAll(async () => {
  skipUnlessGit('2.39');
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

async function dataDir(): Promise<string> {
  const dir = await mkdtemp(join(tmpdir(), 'ga-cli-data-'));
  cleanup.push(() => rm(dir, { recursive: true, force: true }));
  return dir;
}

interface Run {
  readonly code: number;
  readonly stdout: string;
  readonly stderr: string;
}

async function cli(argv: readonly string[]): Promise<Run> {
  const stdout: string[] = [];
  const stderr: string[] = [];
  const code = await runCli(
    argv,
    { stdout: { write: (t) => stdout.push(t) }, stderr: { write: (t) => stderr.push(t) } },
    { env: isolatedNodeEnv(iso) },
  );
  return { code, stdout: stdout.join(''), stderr: stderr.join('') };
}

describe('runCli in process', () => {
  it('doctor --json: git path, version, capabilities, scheduler defaults, watcher backend', async () => {
    const data = await dataDir();
    const r = await cli(['--app-data', data, 'doctor', '--json']);
    expect(r.code).toBe(0);
    expect(r.stderr).toBe('');
    const parsed = schemas.methods['app.doctor'].result.parse(JSON.parse(r.stdout));
    const byId = new Map(parsed.checks.map((c) => [c.id, c]));
    expect(byId.get('git')?.details).toMatchObject({
      version: expect.stringMatching(/^2\.\d+/) as unknown,
      capabilities: { aheadBehindFormat: expect.any(Boolean) as unknown },
    });
    expect(byId.get('git')?.details?.['executable']).toMatch(/git(\.exe)?$/);
    expect(byId.get('scheduler')?.details).toMatchObject({
      maxConcurrent: expect.any(Number) as unknown,
      reservedInteractive: expect.any(Number) as unknown,
    });
    expect(['parcel', 'fs']).toContain(
      (byId.get('watcher')?.details as { backend: string }).backend,
    );
    expect(parsed.checks.every((c) => c.ok)).toBe(true);
  });

  it('doctor as text prints one line per check', async () => {
    const r = await cli(['--app-data', await dataDir(), 'doctor']);
    expect(r.code).toBe(0);
    expect(r.stdout).toMatch(/^git-averse-core \S+ \(protocol \d+\)\n/);
    for (const id of ['git', 'scheduler', 'watcher', 'platform', 'appData']) {
      expect(r.stdout).toContain(`ok   ${id}`);
    }
  });

  it('open <path> status --json is schema-valid', async () => {
    const repo = await repoOf(
      scenarios
        .basic(RepoFixture.in(iso))
        .commit('u', { files: { 'dir with space/ñ ü.txt': 'x\n' } }),
    );
    await repo.writeFile('dir with space/ñ ü.txt', 'changed\n');
    await repo.writeFile('new file.txt', 'n\n');
    const r = await cli(['--app-data', await dataDir(), 'open', repo.path, 'status', '--json']);
    expect(r.code).toBe(0);
    expect(r.stderr).toBe('');
    const status = schemas.methods['status.get'].result.parse(JSON.parse(r.stdout));
    expect(status.entries.map((e) => e.path).sort()).toEqual([
      'dir with space/ñ ü.txt',
      'new file.txt',
    ]);
    expect(status.head).toMatchObject({ kind: 'branch', ref: 'refs/heads/main' });
  });

  it('open <path> graph --json --limit 50 is schema-valid and bounded', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
    const r = await cli([
      '--app-data',
      await dataDir(),
      'open',
      repo.path,
      'graph',
      '--json',
      '--limit',
      '50',
    ]);
    expect(r.code).toBe(0);
    const out = JSON.parse(r.stdout) as {
      handle: unknown;
      rows: { oid: string; subject: string }[];
    };
    const handle = schemas.methods['graph.open'].result.parse(out.handle);
    expect(out.rows.length).toBeGreaterThan(0);
    expect(out.rows.length).toBeLessThanOrEqual(50);
    expect(out.rows.length).toBeLessThanOrEqual(handle.total);
    expect(out.rows.map((x) => x.oid)).toContain(repo.oid('c'));
    for (const row of out.rows) expect(row.oid).toMatch(/^[0-9a-f]{40}$/);
  });

  it('--limit really limits', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
    const r = await cli([
      '--app-data',
      await dataDir(),
      'open',
      repo.path,
      'graph',
      '--json',
      '--limit',
      '2',
    ]);
    expect(r.code).toBe(0);
    expect((JSON.parse(r.stdout) as { rows: unknown[] }).rows.length).toBeLessThanOrEqual(2);
  });

  it('refs, diff, history and details views are schema-valid', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
    const data = await dataDir();
    const base = ['--app-data', data, 'open', repo.path] as const;
    const refs = await cli([...base, 'refs', '--json']);
    expect(refs.code).toBe(0);
    const view = schemas.methods['refs.list'].result.parse(JSON.parse(refs.stdout));
    expect(view.local.map((x) => x.name)).toEqual(
      expect.arrayContaining(['refs/heads/main', 'refs/heads/feature']),
    );

    const diff = await cli([...base, 'diff', '--commit', repo.oid('c'), '--json']);
    expect(diff.code).toBe(0);
    const parsedDiff = schemas.methods['diff.summary'].result.parse(JSON.parse(diff.stdout));
    expect(parsedDiff.files.length).toBeGreaterThan(0);
    const firstPath = parsedDiff.files[0]?.path ?? '';
    const fileDiff = await cli([
      ...base,
      'diff',
      '--commit',
      repo.oid('c'),
      '--file',
      firstPath,
      '--json',
    ]);
    expect(fileDiff.code).toBe(0);
    schemas.methods['diff.file'].result.parse(JSON.parse(fileDiff.stdout));

    const history = await cli([...base, 'history', '--file', 'README.md', '--json']);
    expect(history.code).toBe(0);
    const entries = schemas.methods['history.file'].result.parse(JSON.parse(history.stdout));
    expect(entries.items.length).toBeGreaterThan(0);

    const details = await cli([...base, 'details', '--json']);
    expect(details.code).toBe(0);
    const d = schemas.methods['commit.details'].result.parse(JSON.parse(details.stdout));
    expect(d.commit.oid).toBe(repo.oid('c'));
    const byOid = await cli([...base, 'details', '--commit', repo.oid('a'), '--json']);
    expect(
      schemas.methods['commit.details'].result.parse(JSON.parse(byOid.stdout)).commit.oid,
    ).toBe(repo.oid('a'));
  });

  it('text output of every view is non-empty and free of JSON', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
    await repo.writeFile('README.md', 'edited\n');
    const data = await dataDir();
    for (const view of [
      ['graph'],
      ['refs'],
      ['status'],
      ['diff'],
      ['history', '--file', 'README.md'],
      ['details'],
    ]) {
      const r = await cli(['--app-data', data, 'open', repo.path, ...view]);
      expect(r.code, `${view.join(' ')}: ${r.stderr}`).toBe(0);
      expect(r.stdout.length).toBeGreaterThan(0);
      expect(r.stdout.startsWith('{')).toBe(false);
    }
  });

  it('works with a repository path with spaces, unicode and CRLF content', async () => {
    const repo = await repoOf(scenarios['unicode-paths'](RepoFixture.in(iso)));
    const r = await cli(['--app-data', await dataDir(), 'open', repo.path, 'status', '--json']);
    expect(r.code).toBe(0);
    schemas.methods['status.get'].result.parse(JSON.parse(r.stdout));
    const crlf = await repoOf(scenarios.crlf(RepoFixture.in(iso)));
    const g = await cli(['--app-data', await dataDir(), 'open', crlf.path, 'graph', '--json']);
    expect(g.code).toBe(0);
  });

  it('an empty repository: graph and status work, details says there are no commits', async () => {
    const repo = await repoOf(RepoFixture.in(iso));
    const data = await dataDir();
    const status = await cli(['--app-data', data, 'open', repo.path, 'status']);
    expect(status.code).toBe(0);
    expect(status.stdout).toContain('no commits yet');
    const graph = await cli(['--app-data', data, 'open', repo.path, 'graph', '--json']);
    expect(graph.code).toBe(0);
    const details = await cli(['--app-data', data, 'open', repo.path, 'details']);
    expect(details.code).toBe(1);
    expect(details.stderr).toContain('NotFound');
  });

  it('errors: not a repository, missing path, wrong git', async () => {
    const plain = await mkdtemp(join(tmpdir(), 'ga-plain-'));
    cleanup.push(() => rm(plain, { recursive: true, force: true }));
    const data = await dataDir();
    const notRepo = await cli(['--app-data', data, 'open', plain, 'status']);
    expect(notRepo.code).toBe(1);
    expect(notRepo.stdout).toBe('');
    expect(notRepo.stderr).toMatch(/^error: NotARepository: /);
    const missing = await cli([
      '--app-data',
      data,
      'open',
      join(plain, 'nope'),
      'status',
      '--json',
    ]);
    expect(missing.code).toBe(1);
    expect(JSON.parse(missing.stderr)).toMatchObject({ error: { code: 'NotFound' } });
    const wrongGit = await cli(['--app-data', data, '--git', join(plain, 'no-git'), 'doctor']);
    expect(wrongGit.code).toBe(1);
    expect(wrongGit.stderr).toMatch(/^error: GitNotFound: /);
  });

  it('usage errors exit 2', async () => {
    const r = await cli(['open', '.']);
    expect(r.code).toBe(exitCodes.usage);
    expect(r.stderr).toContain("missing required argument 'view'");
  });
});

interface Spawned {
  readonly code: Promise<number | null>;
  readonly stdout: () => string;
  readonly stderr: () => string;
  signal(name: NodeJS.Signals): void;
}

function runBin(args: readonly string[], cwd: string): Spawned {
  const child = spawn(process.execPath, [...tsxArgs, binFile, ...args], {
    cwd,
    env: { ...iso.env, NODE_NO_WARNINGS: '1' },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let out = '';
  let errOut = '';
  child.stdout.on('data', (d: Buffer) => (out += d.toString('utf8')));
  child.stderr.on('data', (d: Buffer) => (errOut += d.toString('utf8')));
  const code = new Promise<number | null>((resolve) => {
    child.on('close', (c) => {
      resolve(c);
    });
  });
  cleanup.push(() => {
    child.kill('SIGKILL');
    return Promise.resolve();
  });
  return { code, stdout: () => out, stderr: () => errOut, signal: (s) => child.kill(s) };
}

describe('git-averse-core as a process (CLI smoke)', () => {
  it('doctor', async () => {
    const p = runBin(['--app-data', await dataDir(), 'doctor', '--json'], root);
    expect(await p.code).toBe(0);
    expect(schemas.methods['app.doctor'].result.parse(JSON.parse(p.stdout())).checks.length).toBe(
      5,
    );
  }, 60_000);

  it('open . status --json and open . graph --json --limit 50 from inside the repository', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
    const data = await dataDir();
    const status = runBin(['--app-data', data, 'open', '.', 'status', '--json'], repo.path);
    expect(await status.code).toBe(0);
    expect(status.stderr()).toBe('');
    schemas.methods['status.get'].result.parse(JSON.parse(status.stdout()));
    const graph = runBin(
      ['--app-data', data, 'open', '.', 'graph', '--json', '--limit', '50'],
      repo.path,
    );
    expect(await graph.code).toBe(0);
    const out = JSON.parse(graph.stdout()) as { rows: unknown[] };
    expect(out.rows.length).toBeGreaterThan(0);
    expect(out.rows.length).toBeLessThanOrEqual(50);
  }, 60_000);

  it('exit codes: 1 for a failure with a redacted message on stderr, 2 for usage', async () => {
    const plain = await mkdtemp(join(tmpdir(), 'ga-plain-'));
    cleanup.push(() => rm(plain, { recursive: true, force: true }));
    const failed = runBin(['--app-data', await dataDir(), 'open', plain, 'status'], root);
    expect(await failed.code).toBe(1);
    expect(failed.stdout()).toBe('');
    expect(failed.stderr()).toMatch(/^error: NotARepository: /);
    const usage = runBin(['open'], root);
    expect(await usage.code).toBe(2);
    const help = runBin(['--help'], root);
    expect(await help.code).toBe(0);
    expect(help.stdout()).toContain('git-averse-core');
  }, 60_000);

  it('serve --message-port --once starts the worker, reports and exits 0', async () => {
    const p = runBin(['--app-data', await dataDir(), 'serve', '--message-port', '--once'], root);
    expect(await p.code).toBe(0);
    expect(JSON.parse(p.stdout().trim())).toMatchObject({ serving: 'message-port', protocol: 1 });
  }, 60_000);

  it('SIGINT stops a serving process with 130 after shutting the worker down', async () => {
    const p = runBin(['--app-data', await dataDir(), 'serve', '--message-port'], root);
    await eventually(() => p.stdout().includes('serving'), { timeoutMs: 40_000 });
    p.signal('SIGINT');
    expect(await p.code).toBe(130);
  }, 60_000);

  it('serve with a git that does not exist fails with the worker error', async () => {
    const p = runBin(
      [
        '--app-data',
        await dataDir(),
        '--git',
        '/definitely/not/git',
        'serve',
        '--message-port',
        '--once',
      ],
      root,
    );
    expect(await p.code).toBe(1);
    expect(JSON.parse(p.stderr().trim().split('\n').at(-1) ?? '')).toMatchObject({
      error: { code: 'GitNotFound' },
    });
  }, 60_000);
});

describe('startCoreWorker', () => {
  it('an ApiClient over worker_threads drives the core in the worker', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
    const worker = await startCoreWorker({
      core: { appDataDir: await dataDir(), ...gitPathOf(iso) },
      execArgv: [...tsxArgs],
      env: iso.env,
    });
    if (!worker.ok)
      throw new Error(`worker failed: ${worker.error.code} ${worker.error.message.fallback}`);
    const w = worker.value;
    cleanup.push(() => w.close());
    expect(w.protocol).toBe(1);
    const { client } = w;
    const version = await client.call('app.version', {});
    expect(version).toMatchObject({ ok: true, value: { name: 'git-averse' } });
    const opened = await client.call('repos.open', { path: repo.path });
    if (!opened.ok) throw new Error(opened.error.code);
    const handle = await client.call('graph.open', { repoId: opened.value.repoId });
    if (!handle.ok) throw new Error(handle.error.code);
    const rows = await client.call('graph.rows', { handle: handle.value.id, from: 0, to: 20 });
    if (!rows.ok) throw new Error(rows.error.code);
    // Typed arrays cross the port by structured clone.
    expect(rows.value.lanes).toBeInstanceOf(Uint32Array);
    expect(graphRowsFromDto(rows.value).some((r) => r.oid === repo.oid('c'))).toBe(true);
    const status = await client.call('status.get', { repoId: opened.value.repoId });
    expect(status.ok).toBe(true);
    await w.close();
    // The worker is gone: calls fail instead of hanging.
    expect((await client.call('app.version', {})).ok).toBe(false);
  }, 60_000);

  it('reports the worker startup error as a value', async () => {
    const r = await startCoreWorker({
      core: { appDataDir: await dataDir(), gitPath: '/definitely/not/git' },
      execArgv: [...tsxArgs],
      env: iso.env,
    });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('GitNotFound');
  }, 60_000);

  it('a worker that crashes after it is ready ends `exited` and does not crash the host', async () => {
    const dir = await mkdtemp(join(tmpdir(), 'ga-crash-worker-'));
    cleanup.push(() => rm(dir, { recursive: true, force: true }));
    const file = join(dir, 'worker.mjs');
    await writeFile(
      file,
      [
        "import { parentPort } from 'node:worker_threads';",
        "parentPort.postMessage({ type: 'ready', version: 'test', protocol: 1 });",
        "setTimeout(() => { throw new Error('worker exploded'); }, 20);",
        '',
      ].join('\n'),
    );
    const r = await startCoreWorker({ workerFile: pathToFileURL(file), core: {} });
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    cleanup.push(() => r.value.close());
    expect(await r.value.exited).toBe(1);
    // Pending calls fail once the worker is gone instead of hanging.
    expect((await r.value.client.call('app.version', {})).ok).toBe(false);
    await r.value.close();
  }, 30_000);

  it('a worker file that does not exist is an Err, not an exception', async () => {
    const r = await startCoreWorker({
      workerFile: new URL('file:///definitely/not/a/worker.js'),
      core: {},
    });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('Internal');
  }, 30_000);
});
