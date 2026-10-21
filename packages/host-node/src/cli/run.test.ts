import { join } from 'node:path';

import { describe, expect, it, vi } from 'vitest';

import type { GraphRowsDto } from '@git-averse/api';
import { AppError, err, ok, type AsyncResult } from '@git-averse/kernel';
import { FakeEnv } from '@git-averse/testing';

import { mustErr } from '../__fixtures__/helpers.js';
import { logLevelEnvVar } from '../config.js';
import { coreVersion, type Core, type CoreOptions } from '../core.js';

import { exitCodes, runCli, type RunCliOptions } from './run.js';
import type { CoreWorker, CoreWorkerOptions } from './serve.js';

interface Call {
  readonly method: string;
  readonly params: Record<string, unknown>;
  readonly signal?: AbortSignal | undefined;
}

type Answer = object | ((params: Record<string, unknown>) => unknown);

interface Rig {
  readonly calls: Call[];
  readonly created: CoreOptions[];
  readonly disposed: { count: number };
  readonly stdout: string[];
  readonly stderr: string[];
  readonly options: RunCliOptions;
  run(...argv: string[]): Promise<number>;
  out(): string;
  errText(): string;
}

function failure(
  code: 'NotARepository' | 'Cancelled' | 'GitFailed' | 'NotFound',
  fallback = 'bad',
) {
  return {
    ok: false as const,
    error: { code, message: { key: 'k', fallback }, retryable: false, details: {} },
  };
}

function rowsDto(from: number, count: number): GraphRowsDto {
  return {
    from,
    count,
    oids: Array.from({ length: count }, (_, i) => String(from + i).padStart(40, '0')),
    lanes: new Uint32Array(count),
    colors: new Uint32Array(count),
    authorIds: new Int32Array(count).fill(-1),
    times: new Float64Array(count),
    flags: new Uint8Array(count),
    subjects: Array.from({ length: count }, (_, i) => `commit ${String(from + i)}`),
    edgeOffsets: new Uint32Array(count + 1),
    edges: new Uint32Array(0),
    labels: [],
    synthetic: [],
    authors: [],
  };
}

function rig(answers: Record<string, Answer> = {}, extra: Partial<RunCliOptions> = {}): Rig {
  const calls: Call[] = [];
  const created: CoreOptions[] = [];
  const disposed = { count: 0 };
  const stdout: string[] = [];
  const stderr: string[] = [];
  const table: Record<string, Answer> = {
    'repos.open': { ok: true, value: { repoId: 'repo-1', info: {} } },
    'repos.close': { ok: true, value: undefined },
    'graph.close': { ok: true, value: undefined },
    ...answers,
  };
  const call = (method: string, params: Record<string, unknown>, o?: { signal?: AbortSignal }) => {
    calls.push({ method, params, signal: o?.signal });
    const a = table[method];
    if (a === undefined) throw new Error(`unscripted call ${method}`);
    return Promise.resolve(
      typeof a === 'function' ? (a as (p: Record<string, unknown>) => unknown)(params) : a,
    );
  };
  // The CLI only uses `client.call` and `dispose()` of a core; the stub provides exactly that.
  const stub = {
    client: { call },
    dispose: () => {
      disposed.count++;
      return Promise.resolve();
    },
  } as unknown as Core;
  const options: RunCliOptions = {
    create: (o): AsyncResult<Core> => {
      created.push(o);
      return Promise.resolve(ok(stub));
    },
    ...extra,
  };
  const r: Rig = {
    calls,
    created,
    disposed,
    stdout,
    stderr,
    options,
    run: (...argv) =>
      runCli(
        argv,
        { stdout: { write: (t) => stdout.push(t) }, stderr: { write: (t) => stderr.push(t) } },
        options,
      ),
    out: () => stdout.join(''),
    errText: () => stderr.join(''),
  };
  return r;
}

const statusDto = {
  head: { kind: 'branch', ref: 'refs/heads/main', oid: 'a'.repeat(40) },
  entries: [],
  operation: { kind: 'none' },
  untrackedMode: 'all',
  truncated: false,
};

describe('usage', () => {
  it('--help and --version succeed and write to stdout', async () => {
    const h = rig();
    expect(await h.run('--help')).toBe(0);
    expect(h.out()).toContain('Usage: git-averse-core');
    expect(h.out()).toContain('doctor');
    expect(h.out()).toContain('open');
    expect(h.out()).toContain('serve');
    const v = rig();
    expect(await v.run('--version')).toBe(0);
    expect(v.out().trim()).toBe(coreVersion);
    const o = rig();
    expect(await o.run('open', '--help')).toBe(0);
    expect(o.out()).toContain('<path>');
    expect(h.created).toEqual([]);
  });

  it.each([
    [[]],
    [['frobnicate']],
    [['doctor', '--bogus']],
    [['open']],
    [['open', '.']],
    [['open', '.', 'status', 'extra']],
    [['open', '.', 'bogus']],
    [['open', '.', 'history']],
    [['open', '.', 'graph', '--limit', '0']],
    [['open', '.', 'graph', '--limit', 'abc']],
    [['open', '.', 'graph', '--limit', '1.5']],
    [['open', '.', 'graph', '--limit', '-3']],
    [['open', '.', 'graph', '--order', 'sideways']],
    [['open', '.', 'diff', '--spec', 'everything']],
    [['serve']],
    [['--log-level', 'loud', 'doctor']],
    [['--git']],
  ])('%j is a usage error (exit 2) and starts no core', async (argv) => {
    const h = rig();
    expect(await h.run(...argv)).toBe(exitCodes.usage);
    expect(h.created).toEqual([]);
    expect(h.stdout).toEqual([]);
    expect(h.errText()).toMatch(/error:|Usage:/);
  });

  it('the unknown view message lists the views', async () => {
    const h = rig();
    await h.run('open', '.', 'bogus');
    expect(h.errText()).toContain('unknown view "bogus"');
    expect(h.errText()).toContain('graph, refs, status, diff, history, details');
  });

  it('global options reach createCore', async () => {
    const h = rig({
      'app.doctor': { ok: true, value: { version: 'v', protocol: 1, sessions: [], checks: [] } },
    });
    expect(
      await h.run(
        '--git',
        '/opt/my git/git',
        '--app-data',
        '/data dir',
        '--log-level',
        'DEBUG',
        'doctor',
      ),
    ).toBe(0);
    expect(h.created[0]).toMatchObject({
      gitPath: '/opt/my git/git',
      appDataDir: '/data dir',
      logLevel: 'debug',
    });
    expect(h.created[0]?.sinks).toHaveLength(1);
  });

  it('the default log level is error, unless GIT_AVERSE_LOG is set in the environment used', async () => {
    const doctor = {
      'app.doctor': { ok: true, value: { version: 'v', protocol: 1, sessions: [], checks: [] } },
    };
    vi.stubEnv(logLevelEnvVar, 'debug');
    try {
      // The process environment counts only when no environment is injected.
      const fromProcess = rig(doctor);
      await fromProcess.run('doctor');
      expect(fromProcess.created[0]?.logLevel).toBeUndefined();
      // An injected environment without the variable: the CLI default applies.
      const injected = rig(doctor, { env: new FakeEnv() });
      await injected.run('doctor');
      expect(injected.created[0]?.logLevel).toBe('error');
      const injectedWithVar = rig(doctor, {
        env: new FakeEnv({ vars: { [logLevelEnvVar]: 'info' } }),
      });
      await injectedWithVar.run('doctor');
      expect(injectedWithVar.created[0]?.logLevel).toBeUndefined();
    } finally {
      vi.unstubAllEnvs();
    }
    const quiet = rig(doctor);
    await quiet.run('doctor');
    expect(quiet.created[0]?.logLevel).toBe('error');
  });

  it('log lines go to the stderr of the io, never to stdout', async () => {
    const h = rig({
      'app.doctor': { ok: true, value: { version: 'v', protocol: 1, sessions: [], checks: [] } },
    });
    await h.run('doctor');
    const sink = h.created[0]?.sinks?.[0];
    sink?.write({ level: 'error', msg: 'oops', fields: {} });
    expect(h.errText()).toContain('oops');
    expect(h.out()).not.toContain('oops');
  });
});

describe('doctor', () => {
  const report = (ok_: boolean) => ({
    ok: true,
    value: {
      version: '0.1.0',
      protocol: 1,
      sessions: [],
      checks: [{ id: 'git', ok: ok_, message: { key: 'k', fallback: 'git 2.43' } }],
    },
  });

  it('prints the checks and exits 0', async () => {
    const h = rig({ 'app.doctor': report(true) });
    expect(await h.run('doctor')).toBe(0);
    expect(h.out()).toContain('ok   git');
    expect(h.disposed.count).toBe(1);
  });

  it('--json prints one JSON document', async () => {
    const h = rig({ 'app.doctor': report(true) });
    expect(await h.run('doctor', '--json')).toBe(0);
    expect(h.stdout).toHaveLength(1);
    expect(JSON.parse(h.out())).toMatchObject({ version: '0.1.0', checks: [{ id: 'git' }] });
  });

  it('a failing check exits 1 but still prints the report', async () => {
    const h = rig({ 'app.doctor': report(false) });
    expect(await h.run('doctor')).toBe(1);
    expect(h.out()).toContain('FAIL git');
  });

  it('an API error exits 1 with the redacted message on stderr', async () => {
    const h = rig({
      'app.doctor': failure('GitFailed', 'cannot reach https://user:pw999@host.example/r'),
    });
    expect(await h.run('doctor')).toBe(1);
    expect(h.errText()).toMatch(/^error: GitFailed: cannot reach/);
    expect(h.errText()).not.toContain('pw999');
    expect(h.out()).toBe('');
  });
});

describe('createCore failures', () => {
  it('prints the startup error, exits 1 and has nothing to dispose', async () => {
    const h = rig(
      {},
      {
        create: () =>
          Promise.resolve(
            err(
              AppError.create({
                code: 'GitNotFound',
                message: { key: 'k', fallback: 'Git was not found at https://a:b123@x.example' },
              }),
            ),
          ),
      },
    );
    expect(await h.run('open', '.', 'status')).toBe(1);
    expect(h.errText()).toMatch(/^error: GitNotFound: Git was not found at /);
    expect(h.errText()).not.toContain('b123');
    expect(h.disposed.count).toBe(0);
  });

  it('with --json the error is a JSON line on stderr', async () => {
    const h = rig(
      {},
      {
        create: () =>
          Promise.resolve(
            err(
              AppError.create({ code: 'GitNotFound', message: { key: 'k', fallback: 'no git' } }),
            ),
          ),
      },
    );
    expect(await h.run('open', '.', 'status', '--json')).toBe(1);
    expect(JSON.parse(h.errText())).toMatchObject({ error: { code: 'GitNotFound' } });
  });
});

describe('open', () => {
  it('status --json: opens, reads, closes, prints exactly one JSON line', async () => {
    const h = rig({ 'status.get': { ok: true, value: statusDto } });
    expect(await h.run('open', '/work/my repo', 'status', '--json')).toBe(0);
    expect(h.calls.map((c) => c.method)).toEqual(['repos.open', 'status.get', 'repos.close']);
    expect(h.calls[0]?.params).toEqual({ path: '/work/my repo' });
    expect(h.calls[1]?.params).toEqual({ repoId: 'repo-1' });
    expect(h.stdout).toHaveLength(1);
    expect(h.out().endsWith('\n')).toBe(true);
    expect(JSON.parse(h.out())).toEqual(statusDto);
    expect(h.errText()).toBe('');
    expect(h.disposed.count).toBe(1);
  });

  it('relative paths are resolved against the working directory (the API wants absolute ones)', async () => {
    const h = rig({ 'status.get': { ok: true, value: statusDto } });
    expect(await h.run('open', '.', 'status')).toBe(0);
    expect(h.calls[0]?.params).toEqual({ path: process.cwd() });
    const sub = rig({ 'status.get': { ok: true, value: statusDto } });
    await sub.run('open', 'some dir/../other dir', 'status');
    expect(sub.calls[0]?.params).toEqual({ path: join(process.cwd(), 'other dir') });
  });

  it('status as text', async () => {
    const h = rig({ 'status.get': { ok: true, value: statusDto } });
    expect(await h.run('open', '.', 'status')).toBe(0);
    expect(h.out()).toBe('## refs/heads/main\n');
  });

  it('refs', async () => {
    const view = {
      head: { kind: 'unborn' },
      local: [],
      remotes: [],
      tags: [],
      stashes: [],
      counts: { local: 0, remote: 0, tags: 0, stashes: 0 },
      generations: { refs: 0, head: 0, stash: 0 },
    };
    const h = rig({ 'refs.list': { ok: true, value: view } });
    expect(await h.run('open', '.', 'refs', '--json')).toBe(0);
    expect(JSON.parse(h.out())).toEqual(view);
  });

  it('a failing open reports the error, exits 1 and does not read or close anything else', async () => {
    const h = rig({ 'repos.open': failure('NotARepository', '/tmp/x is not a repository') });
    expect(await h.run('open', '/tmp/x', 'status')).toBe(1);
    expect(h.errText()).toBe('error: NotARepository: /tmp/x is not a repository\n');
    expect(h.out()).toBe('');
    expect(h.calls.map((c) => c.method)).toEqual(['repos.open']);
    expect(h.disposed.count).toBe(1);
  });

  it('a failing view still closes the repository and disposes the core', async () => {
    const h = rig({ 'status.get': failure('GitFailed', 'boom') });
    expect(await h.run('open', '.', 'status', '--json')).toBe(1);
    expect(JSON.parse(h.errText())).toMatchObject({ error: { code: 'GitFailed' } });
    expect(h.calls.map((c) => c.method)).toEqual(['repos.open', 'status.get', 'repos.close']);
    expect(h.disposed.count).toBe(1);
  });

  it('Cancelled maps to 130', async () => {
    const h = rig({ 'status.get': failure('Cancelled', 'cancelled') });
    expect(await h.run('open', '.', 'status')).toBe(exitCodes.cancelled);
  });

  it('a pre-aborted signal exits 130 without starting a core', async () => {
    const controller = new AbortController();
    controller.abort();
    const h = rig({}, { signal: controller.signal });
    expect(await h.run('open', '.', 'status')).toBe(130);
    expect(h.created).toEqual([]);
  });

  it('the signal is handed to every API call', async () => {
    const controller = new AbortController();
    const h = rig({ 'status.get': { ok: true, value: statusDto } }, { signal: controller.signal });
    await h.run('open', '.', 'status');
    expect(
      h.calls
        .filter((c) => c.method !== 'repos.close')
        .every((c) => c.signal === controller.signal),
    ).toBe(true);
  });

  it('a stub that throws is reported as Internal (exit 1), not as a crash', async () => {
    const h = rig({
      'status.get': () => {
        throw new Error('defect https://u:secretpw@h.example');
      },
    });
    expect(await h.run('open', '.', 'status')).toBe(1);
    expect(h.errText()).toMatch(/^error: Internal: /);
    expect(h.errText()).not.toContain('secretpw');
    expect(h.disposed.count).toBe(1);
  });
});

describe('open graph', () => {
  const handle = (total: number) => ({
    ok: true,
    value: {
      id: 'g1',
      repoId: 'repo-1',
      refsGeneration: 0,
      total,
      complete: true,
      order: 'topo',
      commitGraph: 'absent',
    },
  });

  it('defaults to 50 commits', async () => {
    const h = rig({
      'graph.open': handle(1000),
      'graph.rows': (p: Record<string, unknown>) => ({
        ok: true,
        value: rowsDto(p['from'] as number, (p['to'] as number) - (p['from'] as number)),
      }),
    });
    expect(await h.run('open', '.', 'graph', '--json')).toBe(0);
    expect(h.calls[1]).toMatchObject({
      method: 'graph.open',
      params: { repoId: 'repo-1', initialLimit: 50 },
    });
    expect(h.calls[2]).toMatchObject({
      method: 'graph.rows',
      params: { handle: 'g1', from: 0, to: 50 },
    });
    const out = JSON.parse(h.out()) as {
      handle: { id: string };
      rows: { row: number; subject: string }[];
    };
    expect(out.handle.id).toBe('g1');
    expect(out.rows).toHaveLength(50);
    expect(out.rows[49]?.subject).toBe('commit 49');
    expect(h.calls.map((c) => c.method).slice(-2)).toEqual(['graph.close', 'repos.close']);
  });

  it('never asks for more rows than the handle has', async () => {
    const h = rig({
      'graph.open': handle(3),
      'graph.rows': (p: Record<string, unknown>) => ({
        ok: true,
        value: rowsDto(p['from'] as number, (p['to'] as number) - (p['from'] as number)),
      }),
    });
    expect(await h.run('open', '.', 'graph', '--json', '--limit', '500')).toBe(0);
    expect(h.calls.filter((c) => c.method === 'graph.rows').map((c) => c.params)).toEqual([
      { handle: 'g1', from: 0, to: 3 },
    ]);
  });

  it('reads in windows of at most 1000 rows', async () => {
    const h = rig({
      'graph.open': handle(2500),
      'graph.rows': (p: Record<string, unknown>) => ({
        ok: true,
        value: rowsDto(p['from'] as number, (p['to'] as number) - (p['from'] as number)),
      }),
    });
    expect(await h.run('open', '.', 'graph', '--json', '--limit', '2500')).toBe(0);
    expect(
      h.calls
        .filter((c) => c.method === 'graph.rows')
        .map((c) => [c.params['from'], c.params['to']]),
    ).toEqual([
      [0, 1000],
      [1000, 2000],
      [2000, 2500],
    ]);
    expect((JSON.parse(h.out()) as { rows: unknown[] }).rows).toHaveLength(2500);
  });

  it('an empty repository prints an empty row list', async () => {
    const h = rig({ 'graph.open': handle(0) });
    expect(await h.run('open', '.', 'graph', '--json')).toBe(0);
    expect(JSON.parse(h.out())).toMatchObject({ rows: [] });
    expect(h.calls.some((c) => c.method === 'graph.rows')).toBe(false);
  });

  it('--order is passed on', async () => {
    const h = rig({ 'graph.open': handle(0) });
    await h.run('open', '.', 'graph', '--order', 'date');
    expect(h.calls[1]?.params).toMatchObject({ order: 'date' });
  });

  it('text output has one line per commit', async () => {
    const h = rig({ 'graph.open': handle(2), 'graph.rows': { ok: true, value: rowsDto(0, 2) } });
    expect(await h.run('open', '.', 'graph', '--limit', '2')).toBe(0);
    expect(h.out().trimEnd().split('\n')).toHaveLength(2);
    expect(h.out()).toContain('commit 1');
  });

  it('a failing rows window stops, reports and still closes the repository', async () => {
    const h = rig({ 'graph.open': handle(5), 'graph.rows': failure('GitFailed', 'rows broke') });
    expect(await h.run('open', '.', 'graph')).toBe(1);
    expect(h.errText()).toContain('rows broke');
    expect(h.calls.at(-1)?.method).toBe('repos.close');
  });
});

describe('open diff, history, details', () => {
  const diff = { ok: true, value: { files: [], truncated: false } };

  it('diff defaults to the worktree', async () => {
    const h = rig({ 'diff.summary': diff });
    expect(await h.run('open', '.', 'diff', '--json')).toBe(0);
    expect(h.calls[1]).toMatchObject({
      method: 'diff.summary',
      params: { spec: { kind: 'worktree' } },
    });
  });

  it.each(['worktree', 'index', 'head'])('diff --spec %s', async (spec) => {
    const h = rig({ 'diff.summary': diff });
    await h.run('open', '.', 'diff', '--spec', spec);
    expect(h.calls[1]?.params['spec']).toEqual({ kind: spec });
  });

  it('diff --commit compares a commit with its parent', async () => {
    const h = rig({ 'diff.summary': diff });
    await h.run('open', '.', 'diff', '--commit', 'ab12');
    expect(h.calls[1]?.params['spec']).toEqual({ kind: 'commit', oid: 'ab12' });
  });

  it('diff --file prints that file', async () => {
    const file = {
      ok: true,
      value: {
        path: 'a b.txt',
        hunks: [
          {
            header: { oldStart: 1, oldLines: 1, newStart: 1, newLines: 1, section: 'fn' },
            lines: [
              { kind: 'del', text: 'old' },
              { kind: 'add', text: 'new' },
              { kind: 'context', text: 'same' },
            ],
          },
        ],
      },
    };
    const h = rig({ 'diff.file': file });
    expect(await h.run('open', '.', 'diff', '--file', 'a b.txt')).toBe(0);
    expect(h.calls[1]).toMatchObject({
      method: 'diff.file',
      params: { path: 'a b.txt', spec: { kind: 'worktree' } },
    });
    expect(h.out()).toBe('@@ -1,1 +1,1 @@ fn\n-old\n+new\n same\n');
  });

  it('diff --file with no hunks says so', async () => {
    const h = rig({ 'diff.file': { ok: true, value: { path: 'x', hunks: [] } } });
    await h.run('open', '.', 'diff', '--file', 'x');
    expect(h.out()).toBe('(no textual changes)\n');
  });

  it('history needs a file; paths with spaces and unicode pass through; limit is capped', async () => {
    const h = rig({ 'history.file': { ok: true, value: { items: [] } } });
    expect(
      await h.run('open', '.', 'history', '--file', 'dir with space/ñ ü.txt', '--limit', '5000'),
    ).toBe(0);
    expect(h.calls[1]).toMatchObject({
      method: 'history.file',
      params: { path: 'dir with space/ñ ü.txt', limit: 1000 },
    });
    expect(h.out()).toBe('(no history)\n');
  });

  it('history without --limit sends none', async () => {
    const h = rig({ 'history.file': { ok: true, value: { items: [] } } });
    await h.run('open', '.', 'history', '--file', 'a');
    expect(h.calls[1]?.params).toEqual({ repoId: 'repo-1', path: 'a' });
  });

  const details = {
    ok: true,
    value: {
      commit: {
        oid: 'a'.repeat(40),
        tree: 'b'.repeat(40),
        parents: [],
        author: { name: 'n', email: 'e', time: 0, offsetMinutes: 0 },
        committer: { name: 'n', email: 'e', time: 0, offsetMinutes: 0 },
        subject: 's',
        body: '',
      },
      parents: [],
      refs: [],
      files: { files: [], truncated: false },
      trailers: [],
      coAuthors: [],
    },
  };

  it('details defaults to HEAD, read from the status', async () => {
    const h = rig({ 'status.get': { ok: true, value: statusDto }, 'commit.details': details });
    expect(await h.run('open', '.', 'details')).toBe(0);
    expect(h.calls.map((c) => c.method)).toEqual([
      'repos.open',
      'status.get',
      'commit.details',
      'repos.close',
    ]);
    expect(h.calls[2]?.params).toEqual({ repoId: 'repo-1', oid: 'a'.repeat(40) });
    expect(h.out()).toContain(`commit ${'a'.repeat(40)}`);
  });

  it('details --commit skips the status call', async () => {
    const h = rig({ 'commit.details': details });
    await h.run('open', '.', 'details', '--commit', 'cafe');
    expect(h.calls.map((c) => c.method)).toEqual(['repos.open', 'commit.details', 'repos.close']);
    expect(h.calls[1]?.params['oid']).toBe('cafe');
  });

  it('details of an unborn branch: NotFound, exit 1', async () => {
    const h = rig({
      'status.get': { ok: true, value: { ...statusDto, head: { kind: 'unborn' } } },
    });
    expect(await h.run('open', '.', 'details')).toBe(1);
    expect(h.errText()).toBe('error: NotFound: The repository has no commits yet.\n');
  });

  it('details whose status call fails reports that error', async () => {
    const h = rig({ 'status.get': failure('GitFailed', 'no status') });
    expect(await h.run('open', '.', 'details')).toBe(1);
    expect(h.errText()).toContain('no status');
  });
});

describe('serve', () => {
  function worker(
    close = vi.fn(() => Promise.resolve()),
    exited: Promise<number> = new Promise<number>(() => undefined),
  ): CoreWorker {
    // `serve` only reads version, protocol, exited and close() of a started worker.
    return {
      client: undefined,
      version: '9.9.9',
      protocol: 3,
      exited,
      close,
    } as unknown as CoreWorker;
  }

  it('--once prints one ready line and shuts the worker down', async () => {
    const close = vi.fn(() => Promise.resolve());
    const start = vi.fn<
      (o: CoreWorkerOptions) => ReturnType<NonNullable<RunCliOptions['startWorker']>>
    >(() => Promise.resolve(ok(worker(close))));
    const h = rig({}, { startWorker: start });
    expect(await h.run('--git', '/g/git', 'serve', '--message-port', '--once')).toBe(0);
    expect(JSON.parse(h.out())).toEqual({ serving: 'message-port', version: '9.9.9', protocol: 3 });
    expect(h.stdout).toHaveLength(1);
    expect(close).toHaveBeenCalledOnce();
    expect(start.mock.calls[0]?.[0]).toMatchObject({ core: { gitPath: '/g/git' } });
  });

  it('forwards the worker options of the caller', async () => {
    const start = vi.fn<
      (o: CoreWorkerOptions) => ReturnType<NonNullable<RunCliOptions['startWorker']>>
    >(() => Promise.resolve(ok(worker())));
    const h = rig({}, { startWorker: start, worker: { execArgv: ['--import', 'tsx'] } });
    await h.run('serve', '--message-port', '--once');
    expect(start.mock.calls[0]?.[0]).toMatchObject({ execArgv: ['--import', 'tsx'] });
  });

  it('without --once it serves until aborted, then closes and exits 130', async () => {
    const close = vi.fn(() => Promise.resolve());
    const controller = new AbortController();
    const h = rig(
      {},
      { startWorker: () => Promise.resolve(ok(worker(close))), signal: controller.signal },
    );
    const running = h.run('serve', '--message-port');
    await vi.waitFor(() => {
      expect(h.stdout).toHaveLength(1);
    });
    expect(close).not.toHaveBeenCalled();
    controller.abort();
    expect(await running).toBe(130);
    expect(close).toHaveBeenCalledOnce();
  });

  it('a worker that dies while serving: JSON error on stderr, exit 1, not 130', async () => {
    const close = vi.fn(() => Promise.resolve());
    let died: (code: number) => void = () => undefined;
    const exited = new Promise<number>((resolve) => {
      died = resolve;
    });
    const controller = new AbortController();
    const h = rig(
      {},
      {
        startWorker: () => Promise.resolve(ok(worker(close, exited))),
        signal: controller.signal,
      },
    );
    const running = h.run('serve', '--message-port');
    await vi.waitFor(() => {
      expect(h.stdout).toHaveLength(1);
    });
    died(7);
    expect(await running).toBe(1);
    expect(close).toHaveBeenCalledOnce();
    expect(JSON.parse(h.errText())).toMatchObject({
      error: { code: 'Internal', message: { params: { exitCode: 7 } } },
    });
  });

  it('--once ignores a worker that exits during the shutdown', async () => {
    const h = rig(
      {},
      { startWorker: () => Promise.resolve(ok(worker(undefined, Promise.resolve(0)))) },
    );
    expect(await h.run('serve', '--message-port', '--once')).toBe(0);
    expect(h.errText()).toBe('');
  });

  it('a worker that cannot start: JSON error on stderr, exit 1', async () => {
    const h = rig(
      {},
      {
        startWorker: () =>
          Promise.resolve(
            err(
              AppError.create({ code: 'GitNotFound', message: { key: 'k', fallback: 'no git' } }),
            ),
          ),
      },
    );
    expect(await h.run('serve', '--message-port', '--once')).toBe(1);
    expect(JSON.parse(h.errText())).toMatchObject({ error: { code: 'GitNotFound' } });
    expect(h.out()).toBe('');
  });
});

it('mustErr helper is exercised for type narrowing', () => {
  expect(mustErr(err(AppError.cancelled())).code).toBe('Cancelled');
});
