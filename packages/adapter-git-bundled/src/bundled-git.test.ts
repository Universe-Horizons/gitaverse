import { assert as fcAssert, oneof, property, string, stringMatching } from 'fast-check';
import { describe, expect, it } from 'vitest';

import type { Platform } from '@git-averse/ports';
import {
  FakeEnv,
  FakeProcessSpawner,
  InMemoryFileSystem,
  RecordingLogger,
} from '@git-averse/testing';

import {
  BundledGitStrategy,
  LocatorChain,
  SystemGitStrategy,
  bundleDirName,
  bundleRootEnvVar,
  defaultLocatorChain,
  resolveBundledGit,
  type LocatorStrategy,
} from './bundled-git.js';

const root = '/opt/app/git';
const exe = '/opt/app/git/linux-x64/bin/git';

function setup(
  o: {
    platform?: Platform;
    vars?: Record<string, string>;
    files?: Record<string, string>;
    version?: string | null;
    exit?: number;
  } = {},
) {
  const platform = o.platform ?? 'linux';
  const env = new FakeEnv({ platform, vars: { PATH: '/usr/bin', ...o.vars } });
  const fs = new InMemoryFileSystem({ windows: platform === 'win32' });
  fs.seed(o.files ?? { [exe]: 'bin' });
  const spawner = new FakeProcessSpawner();
  const logger = new RecordingLogger();
  return { env, fs, spawner, logger, deps: { env, fs, spawner, logger } };
}

function answer(s: FakeProcessSpawner, executable: string, text: string, exit = 0): void {
  s.on({ executable, args: ['--version'], exact: true })
    .stdout(text)
    .exit(exit)
    .persist();
}

describe('resolveBundledGit', () => {
  it.each([
    ['linux', 'x64', '/r', '/r/linux-x64/bin/git'],
    ['darwin', 'arm64', '/r', '/r/darwin-arm64/bin/git'],
    ['win32', 'x64', 'C:\\App\\git', 'C:\\App\\git\\win32-x64\\cmd\\git.exe'],
  ] as const)('%s %s', (platform, arch, r, expected) => {
    expect(resolveBundledGit(platform, arch, r)?.executable).toBe(expected);
  });

  it('puts the bundle under <root>/<platform>-<arch>', () => {
    expect(resolveBundledGit('linux', 'x64', '/r')).toEqual({
      dir: '/r/linux-x64',
      executable: '/r/linux-x64/bin/git',
    });
    expect(resolveBundledGit('win32', 'arm64', '\\\\srv\\share')?.dir).toBe(
      '\\\\srv\\share\\win32-arm64',
    );
    expect(bundleDirName('darwin', 'arm64')).toBe('darwin-arm64');
  });

  it('rejects relative roots, empty roots and path-like architectures', () => {
    expect(resolveBundledGit('linux', 'x64', 'rel/dir')).toBeUndefined();
    expect(resolveBundledGit('linux', 'x64', '')).toBeUndefined();
    expect(resolveBundledGit('win32', 'x64', '/posix')).toBeUndefined();
    for (const arch of ['', '../x', 'x/y', 'x y', 'x\\y']) {
      expect(resolveBundledGit('linux', arch, '/r')).toBeUndefined();
    }
  });

  it('never escapes the root (property)', () => {
    const archs = oneof(string(), stringMatching(/^[A-Za-z0-9_./\\]{0,8}$/));
    fcAssert(
      property(archs, (arch) => {
        const l = resolveBundledGit('linux', arch, '/r');
        if (l === undefined) return;
        expect(l.dir).toBe(`/r/linux-${arch}`);
        expect(l.executable).toBe(`/r/linux-${arch}/bin/git`);
      }),
    );
  });
});

describe('BundledGitStrategy', () => {
  it('locates the bundle and returns the locator installation unchanged', async () => {
    const s = setup({
      vars: { GIT_EXEC_PATH: '/evil/libexec', HOME: '/home/u' },
      files: {
        [exe]: 'bin',
        '/opt/app/git/linux-x64/libexec/git-core/git-add': 'x',
      },
    });
    answer(s.spawner, exe, 'git version 2.45.2\n');
    const r = await new BundledGitStrategy(s.deps, { bundleRoot: root, arch: 'x64' }).locate();
    if (!r.ok || r.value === null) throw new Error('bundle not located');
    expect(r.value.executable).toBe(exe);
    expect(r.value.version.raw).toBe('2.45.2');
    expect(r.value.platform).toBe('linux');
    // Only the allowlisted inherited environment; no exec-path redirection of any origin.
    expect(r.value.env).toEqual({ PATH: '/usr/bin', HOME: '/home/u' });
    expect(Object.isFrozen(r.value)).toBe(true);
    expect(s.spawner.calls.map((c) => c.spec.executable)).toEqual([exe]);
  });

  it('locates a Windows bundle under cmd\\git.exe', async () => {
    const w = setup({ platform: 'win32', files: { 'C:\\g\\win32-x64\\cmd\\git.exe': 'x' } });
    answer(w.spawner, 'C:\\g\\win32-x64\\cmd\\git.exe', 'git version 2.45.1.windows.1\n');
    const wr = await new BundledGitStrategy(w.deps, { bundleRoot: 'C:\\g', arch: 'x64' }).locate();
    if (!wr.ok || wr.value === null) throw new Error('bundle not located');
    expect(wr.value.executable).toBe('C:\\g\\win32-x64\\cmd\\git.exe');
    expect(wr.value.platform).toBe('win32');
  });

  it('uses the architecture to pick the bundle', async () => {
    const arm = '/opt/app/git/linux-arm64/bin/git';
    const s = setup({ files: { [exe]: 'x', [arm]: 'x' } });
    answer(s.spawner, exe, 'git version 2.45.0\n');
    answer(s.spawner, arm, 'git version 2.45.0\n');
    const r = await new BundledGitStrategy(s.deps, { bundleRoot: root, arch: 'arm64' }).locate();
    expect(r.ok && r.value?.executable).toBe(arm);
  });

  it('reads the root from the environment variable', async () => {
    const s = setup({ vars: { [bundleRootEnvVar]: root } });
    answer(s.spawner, exe, 'git version 2.43.0\n');
    const r = await new BundledGitStrategy(s.deps, { arch: 'x64' }).locate();
    expect(r.ok && r.value?.executable).toBe(exe);
  });

  it('returns null without a root, with a relative root and with the toggle on', async () => {
    const s = setup();
    expect(await new BundledGitStrategy(s.deps).locate()).toEqual({ ok: true, value: null });
    expect(await new BundledGitStrategy(s.deps, { bundleRoot: 'rel' }).locate()).toEqual({
      ok: true,
      value: null,
    });
    answer(s.spawner, exe, 'git version 2.43.0\n');
    const on = new BundledGitStrategy(s.deps, {
      bundleRoot: root,
      arch: 'x64',
      useSystemGit: true,
    });
    expect(await on.locate()).toEqual({ ok: true, value: null });
    expect(s.spawner.calls).toHaveLength(0);
    const off = await on.locate({ useSystemGit: false });
    expect(off.ok && off.value !== null).toBe(true);
    const per = new BundledGitStrategy(s.deps, { bundleRoot: root, arch: 'x64' });
    expect(await per.locate({ useSystemGit: true })).toEqual({ ok: true, value: null });
  });

  it('returns null for a missing, broken, unparsable or too old bundle', async () => {
    const missing = setup({ files: {} });
    const o = { bundleRoot: root, arch: 'x64' };
    expect(await new BundledGitStrategy(missing.deps, o).locate()).toEqual({
      ok: true,
      value: null,
    });

    const broken = setup();
    answer(broken.spawner, exe, '', 127);
    expect(await new BundledGitStrategy(broken.deps, o).locate()).toEqual({
      ok: true,
      value: null,
    });

    const junk = setup();
    answer(junk.spawner, exe, 'hello\n');
    expect(await new BundledGitStrategy(junk.deps, o).locate()).toEqual({ ok: true, value: null });

    const old = setup();
    answer(old.spawner, exe, 'git version 2.30.0\n');
    expect(await new BundledGitStrategy(old.deps, o).locate()).toEqual({ ok: true, value: null });
    expect(old.logger.messages('debug')).toContain('git.bundled.unusable');
  });

  it('enforces a pinned version', async () => {
    const s = setup();
    answer(s.spawner, exe, 'git version 2.45.2\n');
    const mk = (v: string) =>
      new BundledGitStrategy(s.deps, { bundleRoot: root, arch: 'x64', expectedVersion: v });
    expect((await mk('2.45.2').locate()).ok).toBe(true);
    const ok1 = await mk('2.45').locate();
    expect(ok1.ok && ok1.value).toBe(null);
    expect(s.logger.messages('warn')).toContain('git.bundled.versionMismatch');
    const bad = await mk('latest').locate();
    expect(bad.ok && bad.value).toBe(null);
  });

  it('propagates cancellation and timeouts', async () => {
    const s = setup();
    const c = new AbortController();
    c.abort();
    const st = new BundledGitStrategy(s.deps, { bundleRoot: root, arch: 'x64' });
    const r = await st.locate({ signal: c.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');

    s.spawner.on({ executable: exe, args: ['--version'], exact: true }).signal('SIGKILL');
    const t = await st.locate({ timeoutMs: 20 });
    expect(!t.ok && t.error.code).toBe('Timeout');
  });
});

describe('SystemGitStrategy and LocatorChain', () => {
  it('finds git on PATH, returns null when absent', async () => {
    const s = setup({ files: { '/usr/bin/git': 'x' } });
    answer(s.spawner, '/usr/bin/git', 'git version 2.43.0\n');
    const r = await new SystemGitStrategy(s.deps).locate();
    expect(r.ok && r.value?.executable).toBe('/usr/bin/git');
    const none = setup({ files: {} });
    expect(await new SystemGitStrategy(none.deps).locate()).toEqual({ ok: true, value: null });
  });

  it('honours a preferred path and propagates cancellation', async () => {
    const s = setup({ files: { '/x/git': 'x' } });
    answer(s.spawner, '/x/git', 'git version 2.43.0\n');
    const r = await new SystemGitStrategy(s.deps, '/x/git').locate();
    expect(r.ok && r.value?.executable).toBe('/x/git');
    const c = new AbortController();
    c.abort();
    const a = await new SystemGitStrategy(s.deps).locate({ signal: c.signal });
    expect(!a.ok && a.error.code).toBe('Cancelled');
  });

  it('tries strategies in order and stops at the first hit', async () => {
    const calls: string[] = [];
    const fakeInst = { executable: '/g' } as never;
    const s = (name: string, value: unknown): LocatorStrategy => ({
      locate: () => {
        calls.push(name);
        return Promise.resolve({ ok: true as const, value: value as never });
      },
    });
    const r = await new LocatorChain([s('a', null), s('b', fakeInst), s('c', fakeInst)]).locate();
    expect(r).toEqual({ ok: true, value: fakeInst });
    expect(calls).toEqual(['a', 'b']);
    expect(await new LocatorChain([]).locate()).toEqual({ ok: true, value: null });
  });

  it('stops the chain on an error and on cancellation', async () => {
    const e = { ok: false as const, error: { code: 'Timeout' } as never };
    const seen: string[] = [];
    const chain = new LocatorChain([
      { locate: () => Promise.resolve(e) },
      {
        locate: () => {
          seen.push('x');
          return Promise.resolve({ ok: true as const, value: null });
        },
      },
    ]);
    expect(await chain.locate()).toBe(e);
    expect(seen).toEqual([]);
    const c = new AbortController();
    c.abort();
    const r = await chain.locate({ signal: c.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
  });

  it('defaultLocatorChain falls back to system git when the bundle is absent or toggled off', async () => {
    const s = setup({ files: { '/usr/bin/git': 'x', [exe]: 'x' } });
    answer(s.spawner, '/usr/bin/git', 'git version 2.43.0\n');
    answer(s.spawner, exe, 'git version 2.45.0\n');
    const chain = defaultLocatorChain(s.deps, { bundleRoot: root, arch: 'x64' });
    const bundled = await chain.locate();
    expect(bundled.ok && bundled.value?.executable).toBe(exe);
    const sys = await chain.locate({ useSystemGit: true });
    expect(sys.ok && sys.value?.executable).toBe('/usr/bin/git');
  });
});
