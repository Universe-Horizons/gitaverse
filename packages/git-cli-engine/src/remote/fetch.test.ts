import { describe, expect, it } from 'vitest';

import { AppError } from '@git-averse/kernel';

import {
  OID_A,
  OID_B,
  OID_C,
  controllableStack,
  drain,
  expectErr,
  fakeStack,
  flush,
  tail,
  unwrap,
} from './__fixtures__/fake-stack.js';
import { diffSnapshots, parseRefSnapshot } from './fetch.js';
import type { FetchOptions } from './types.js';

const enc = new TextEncoder();
const snap = (pairs: [string, string][]): string => pairs.map(([r, o]) => `${o} ${r}\n`).join('');

function fetchArgs(s: ReturnType<typeof fakeStack>): string[] {
  const all = s.argvs();
  const f = all.find((a) => a.includes('fetch'));
  if (f === undefined) throw new Error('no fetch spawned');
  return f;
}

async function runFetch(
  opts: FetchOptions,
  o = {},
  platform?: 'win32',
): Promise<{ s: ReturnType<typeof fakeStack>; args: string[] }> {
  const s = fakeStack(platform === undefined ? {} : { platform });
  s.spawner.on(['for-each-ref']).stdout('').times(2);
  s.spawner.on(['fetch']).exit(0);
  unwrap(await s.remote.fetch(s.repo, opts, o).result);
  return { s, args: fetchArgs(s) };
}

describe('parseRefSnapshot / diffSnapshots', () => {
  it('parses refs, skipping internal refs and junk lines', () => {
    const m = parseRefSnapshot(
      enc.encode(
        snap([
          ['refs/heads/main', OID_A],
          ['refs/git-averse/undo', OID_B],
          ['refs/tags/ünï', OID_C],
        ]) +
          'garbage\nnot-an-oid refs/x\n' +
          `${OID_A} \n`,
      ),
    );
    expect([...m.entries()]).toEqual([
      ['refs/heads/main', OID_A],
      ['refs/tags/ünï', OID_C],
    ]);
  });

  it('reports created, updated and deleted refs sorted by name', () => {
    const before = new Map([
      ['refs/remotes/origin/main', OID_A],
      ['refs/remotes/origin/gone', OID_B],
      ['refs/tags/same', OID_C],
    ]);
    const after = new Map([
      ['refs/remotes/origin/main', OID_B],
      ['refs/remotes/origin/new', OID_C],
      ['refs/tags/same', OID_C],
    ]);
    expect(diffSnapshots(before, after)).toEqual([
      { ref: 'refs/remotes/origin/gone', kind: 'deleted', from: OID_B, to: null },
      { ref: 'refs/remotes/origin/main', kind: 'updated', from: OID_A, to: OID_B },
      { ref: 'refs/remotes/origin/new', kind: 'created', from: null, to: OID_C },
    ]);
  });
});

describe('fetch argv', () => {
  it('one remote: --progress, end-of-options, kill class (no default timeout)', async () => {
    const { args } = await runFetch({ remotes: ['origin'] });
    expect(args).toEqual([
      '--literal-pathspecs',
      'fetch',
      '--progress',
      '--end-of-options',
      'origin',
    ]);
  });

  it('prune, prune-tags, tags, depth', async () => {
    const { args } = await runFetch({ remotes: ['origin'], prune: true, tags: true, depth: 3 });
    expect(args).toEqual([
      '--literal-pathspecs',
      'fetch',
      '--prune',
      '--tags',
      '--depth=3',
      '--progress',
      '--end-of-options',
      'origin',
    ]);
    expect((await runFetch({ remotes: ['origin'], pruneTags: true, tags: false })).args).toEqual([
      '--literal-pathspecs',
      'fetch',
      '--prune',
      '--prune-tags',
      '--no-tags',
      '--progress',
      '--end-of-options',
      'origin',
    ]);
    expect((await runFetch({ remotes: ['origin'], unshallow: true })).args).toContain(
      '--unshallow',
    );
  });

  it('several remotes use --multiple; all remotes use --all', async () => {
    expect((await runFetch({ remotes: ['origin', 'up'] })).args).toEqual([
      '--literal-pathspecs',
      'fetch',
      '--multiple',
      '--progress',
      '--end-of-options',
      'origin',
      'up',
    ]);
    expect((await runFetch({ remotes: 'all', prune: true })).args).toEqual([
      '--literal-pathspecs',
      'fetch',
      '--prune',
      '--all',
      '--progress',
    ]);
  });

  it('refspecs follow the single remote', async () => {
    const { args } = await runFetch({
      remotes: ['origin'],
      refspecs: ['+refs/heads/*:refs/remotes/origin/*', 'refs/tags/v1:refs/tags/v1'],
    });
    expect(args.slice(-3)).toEqual([
      'origin',
      '+refs/heads/*:refs/remotes/origin/*',
      'refs/tags/v1:refs/tags/v1',
    ]);
  });

  it('refuses invalid combinations without spawning', async () => {
    const s = fakeStack();
    const bad: FetchOptions[] = [
      { remotes: [] },
      { remotes: ['-x'] },
      { remotes: ['a', 'a'] },
      { remotes: ['a', 'b'], refspecs: ['main'] },
      { remotes: 'all', refspecs: ['main'] },
      { remotes: ['a'], refspecs: ['-x'] },
      { remotes: ['a'], depth: 0 },
      { remotes: ['a'], depth: 2, unshallow: true },
    ];
    for (const opts of bad) expectErr(await s.remote.fetch(s.repo, opts).result, 'InvalidArgument');
    expect(s.spawner.calls).toHaveLength(0);
  });
});

describe('fetch behaviour', () => {
  it('reports ref changes from before/after snapshots and streams progress', async () => {
    const s = fakeStack();
    s.spawner.on(['for-each-ref']).stdout(snap([['refs/remotes/origin/main', OID_A]]));
    s.spawner
      .on(['fetch'])
      .stderr(
        'remote: Counting objects:  50% (1/2)        \rremote: Counting objects: 100% (2/2), done.        \nFrom /srv/r\n   aaaa..bbbb  main -> origin/main\n',
      )
      .exit(0);
    s.spawner.on(['for-each-ref']).stdout(
      snap([
        ['refs/remotes/origin/main', OID_B],
        ['refs/tags/v1', OID_C],
      ]),
    );
    const { events, result } = await drain(s.remote.fetch(s.repo, { remotes: ['origin'] }));
    expect(unwrap(result).updates).toEqual([
      { ref: 'refs/remotes/origin/main', kind: 'updated', from: OID_A, to: OID_B },
      { ref: 'refs/tags/v1', kind: 'created', from: null, to: OID_C },
    ]);
    expect(events.map((e) => e.kind)).toEqual(['progress', 'progress', 'message', 'message']);
    expect(events[1]).toMatchObject({ source: 'remote', phase: 'counting', done: true });
    expect(s.envOf(1)['GIT_OPTIONAL_LOCKS']).toBeUndefined();
    expect(s.envOf(0)['GIT_OPTIONAL_LOCKS']).toBe('0');
  });

  it('a failing after-snapshot still succeeds with no updates (logged)', async () => {
    const s = fakeStack();
    s.spawner.on(['for-each-ref']).stdout('');
    s.spawner.on(['fetch']).exit(0);
    s.spawner.on(['for-each-ref']).stderr('fatal: boom\n').exit(128);
    expect(unwrap(await s.remote.fetch(s.repo, { remotes: ['origin'] }).result)).toEqual({
      updates: [],
    });
    expect(s.logger.records.some((r) => r.msg === 'remote.fetch.snapshotFailed')).toBe(true);
  });

  it('a failing before-snapshot fails the fetch without running it', async () => {
    const s = fakeStack();
    s.spawner.on(['for-each-ref']).stderr('fatal: not a git repository\n').exit(128);
    expectErr(await s.remote.fetch(s.repo, { remotes: ['origin'] }).result, 'NotARepository');
    expect(s.spawner.calls).toHaveLength(1);
  });

  it('classifies network and auth failures', async () => {
    const s = fakeStack();
    s.spawner.on(['for-each-ref']).stdout('').times(2);
    s.spawner
      .on(['fetch'])
      .stderr("fatal: Authentication failed for 'https://example.com/r.git/'\n")
      .exit(128);
    s.spawner
      .on(['fetch'])
      .stderr(
        "fatal: unable to access 'https://example.com/r.git/': Could not resolve host: example.com\n",
      )
      .exit(128);
    expectErr(await s.remote.fetch(s.repo, { remotes: ['origin'] }).result, 'AuthFailed');
    const e = expectErr(await s.remote.fetch(s.repo, { remotes: ['origin'] }).result, 'Io');
    expect(e.retryable).toBe(true);
  });

  it('injects the askpass and proxy environment (askpass replaces the inherited one)', async () => {
    const env = {
      GIT_ASKPASS: '/tmp/a/askpass.sh',
      SSH_ASKPASS: '/tmp/a/askpass.sh',
      SSH_ASKPASS_REQUIRE: 'force',
      GIT_AVERSE_ASKPASS_SOCKET: '/tmp/a/s',
      GIT_AVERSE_ASKPASS_TOKEN: 'ab12',
    };
    const { s } = await runFetch(
      { remotes: ['origin'] },
      { askpass: { env, pending: 0 }, proxy: { url: 'http://proxy:3128', caInfo: '/ca.pem' } },
    );
    const fetchEnv = s.envOf(1);
    expect(fetchEnv).toMatchObject({
      ...env,
      https_proxy: 'http://proxy:3128',
      GIT_SSL_CAINFO: '/ca.pem',
      GIT_TERMINAL_PROMPT: '0',
    });
    expect(s.envOf(0)['GIT_ASKPASS']).toBe('/usr/bin/user-askpass');
  });

  it('refuses a foreign askpass variable or a bad proxy before running anything', async () => {
    const s = fakeStack();
    s.spawner.on(['for-each-ref']).stdout('').persist();
    expectErr(
      await s.remote.fetch(
        s.repo,
        { remotes: ['o'] },
        { askpass: { env: { GIT_SSH_COMMAND: 'x' }, pending: 0 } },
      ).result,
      'InvalidArgument',
    );
    expectErr(
      await s.remote.fetch(s.repo, { remotes: ['o'] }, { proxy: { url: 'http://u:p@proxy:1' } })
        .result,
      'InvalidArgument',
    );
    expect(s.argvs().some((a) => a.includes('fetch'))).toBe(false);
  });

  it('closes cat-file pools before a fetch on Windows only (default policy)', async () => {
    expect((await runFetch({ remotes: ['origin'] })).s.pools.disposed).toEqual([]);
    expect((await runFetch({ remotes: ['origin'] }, {}, 'win32')).s.pools.disposed).toEqual([
      'repo-1',
    ]);
  });

  it('honours the always/never pool policies', async () => {
    for (const [policy, expected] of [
      ['always', ['repo-1']],
      ['never', []],
    ] as const) {
      const s = fakeStack({ platform: 'win32', deps: { poolDisposal: policy } });
      s.spawner.on(['for-each-ref']).stdout('').times(2);
      s.spawner.on(['fetch']).exit(0);
      unwrap(await s.remote.fetch(s.repo, { remotes: ['origin'] }).result);
      expect(s.pools.disposed).toEqual(expected);
    }
  });

  it('caps buffered stdout (Io outputTooLarge)', async () => {
    const s = fakeStack({ deps: { maxOutputBytes: 4 } });
    s.spawner.on(['for-each-ref']).stdout('');
    s.spawner.on(['fetch']).stdout('0123456789').hang();
    const e = expectErr(await s.remote.fetch(s.repo, { remotes: ['origin'] }).result, 'Io');
    expect(e.details['reason']).toBe('outputTooLarge');
  });

  it('a pre-aborted call is Cancelled without spawning', async () => {
    const s = fakeStack();
    const c = new AbortController();
    c.abort();
    expectErr(
      await s.remote.fetch(s.repo, { remotes: ['origin'] }, { signal: c.signal }).result,
      'Cancelled',
    );
    expect(s.spawner.calls).toHaveLength(0);
  });
});

describe('fetch cancellation, watchdog and lock policy', () => {
  async function started(s: ReturnType<typeof controllableStack>, o = {}) {
    const op = s.remote.fetch(s.repo, { remotes: ['origin'] }, o);
    const snapshot = await s.spawner.next();
    snapshot.emitStdout(`${OID_A} refs/remotes/origin/main\n`);
    snapshot.exit(0);
    const proc = await s.spawner.next();
    expect(tail(proc.spec.args)).toContain('fetch');
    return { op, proc };
  }

  it('cancel() kills the process tree and returns Cancelled', async () => {
    const s = controllableStack();
    const { op, proc } = await started(s);
    op.cancel();
    expect(await proc.killed).toBe('tree');
    expectErr(await op.result, 'Cancelled');
    const c = await op.completion;
    expect(!c.ok && c.error.code).toBe('Cancelled');
  });

  it('the call signal kills too; a Timeout reason stays Timeout', async () => {
    const s = controllableStack();
    const controller = new AbortController();
    const { op, proc } = await started(s, { signal: controller.signal });
    controller.abort(AppError.timeout(10));
    expect(await proc.killed).toBe('tree');
    expectErr(await op.result, 'Timeout');
  });

  it('removes locks that appeared during a killed fetch, keeps pre-existing and out-of-scope ones', async () => {
    const s = controllableStack();
    s.fs.seed({ '/work/my repo/.git/refs/remotes/origin/old.lock': '' });
    const { op, proc } = await started(s);
    await s.clock.advance(5);
    s.fs.seed({
      '/work/my repo/.git/refs/remotes/origin/main.lock': '',
      '/work/my repo/.git/packed-refs.lock': '',
      '/work/my repo/.git/index.lock': '',
    });
    op.cancel();
    await proc.killed;
    expectErr(await op.result, 'Cancelled');
    expect(await s.fs.exists('/work/my repo/.git/refs/remotes/origin/main.lock')).toBe(false);
    expect(await s.fs.exists('/work/my repo/.git/packed-refs.lock')).toBe(false);
    expect(await s.fs.exists('/work/my repo/.git/refs/remotes/origin/old.lock')).toBe(true);
    expect(await s.fs.exists('/work/my repo/.git/index.lock')).toBe(true);
  });

  it('a failing fetch (not killed) never removes locks', async () => {
    const s = controllableStack();
    const { op, proc } = await started(s);
    s.fs.seed({ '/work/my repo/.git/packed-refs.lock': '' });
    proc.emitStderr("fatal: couldn't find remote ref nope\n");
    proc.exit(128);
    expectErr(await op.result, 'NotFound');
    expect(await s.fs.exists('/work/my repo/.git/packed-refs.lock')).toBe(true);
  });

  it('watchdog: no output for stallTimeoutMs kills the tree → Timeout(networkStalled)', async () => {
    const s = controllableStack({ deps: { stallTimeoutMs: 1000 } });
    const { op, proc } = await started(s);
    await s.clock.advance(999);
    await flush();
    expect(proc.killMode).toBeUndefined();
    await s.clock.advance(1);
    expect(await proc.killed).toBe('tree');
    const e = expectErr(await op.result, 'Timeout');
    expect(e.details).toMatchObject({ reason: 'networkStalled', stallTimeoutMs: 1000 });
  });

  it('watchdog: output re-arms the timer', async () => {
    const s = controllableStack();
    const { op, proc } = await started(s, { stallTimeoutMs: 1000 });
    for (let i = 0; i < 5; i++) {
      await s.clock.advance(800);
      proc.emitStderr(`Receiving objects:  ${String(i * 10)}% (${String(i)}/10)\r`);
      await flush();
    }
    expect(proc.killMode).toBeUndefined();
    proc.exit(0);
    const after = await s.spawner.next();
    after.emitStdout(`${OID_B} refs/remotes/origin/main\n`);
    after.exit(0);
    const { result, events } = await drain(op);
    expect(unwrap(result).updates).toHaveLength(1);
    expect(events.length).toBeGreaterThan(0);
  });

  it('watchdog: never kills while an askpass prompt is pending', async () => {
    const s = controllableStack();
    const askpass = { env: { GIT_ASKPASS: '/a' }, pending: 1 };
    const { op, proc } = await started(s, { stallTimeoutMs: 100, askpass });
    await s.clock.advance(1000);
    await flush();
    expect(proc.killMode).toBeUndefined();
    askpass.pending = 0;
    await s.clock.advance(100);
    expect(await proc.killed).toBe('tree');
    expectErr(await op.result, 'Timeout');
  });

  it('watchdog disabled with Infinity', async () => {
    const s = controllableStack();
    const { op, proc } = await started(s, { stallTimeoutMs: Number.POSITIVE_INFINITY });
    await s.clock.advance(10_000_000);
    await flush();
    expect(proc.killMode).toBeUndefined();
    proc.exit(0);
    const after = await s.spawner.next();
    after.exit(0);
    unwrap(await op.result);
  });
});
