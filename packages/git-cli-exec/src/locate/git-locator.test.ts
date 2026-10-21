import { describe, expect, it } from 'vitest';

import { unsafeRepoId, unsafeRepoPath, type RepositoryInfo } from '@git-averse/domain';
import {
  FakeEnv,
  FakeProcessSpawner,
  InMemoryFileSystem,
  RecordingLogger,
} from '@git-averse/testing';

import { fakeInstallation, unwrap, unwrapErr } from '../__fixtures__/helpers.js';

import {
  GitLocator,
  commitGraphChunkIds,
  maxCommitGraphProbeBytes,
  wellKnownGitPaths,
} from './git-locator.js';
import {
  capabilitiesFor,
  compareGitVersions,
  gitAtLeast,
  parseGitVersion,
} from './installation.js';

function versionOf(spawner: FakeProcessSpawner, executable: string, text: string, exit = 0): void {
  spawner
    .on({ executable, args: ['--version'], exact: true })
    .stdout(text)
    .exit(exit);
}

function locator(env: FakeEnv, fs: InMemoryFileSystem, spawner: FakeProcessSpawner): GitLocator {
  return new GitLocator({ env, fs, spawner, logger: new RecordingLogger() });
}

describe('GitLocator.locate', () => {
  it('finds git on PATH (first absolute entry wins) and filters the environment', async () => {
    const env = new FakeEnv({
      platform: 'linux',
      vars: {
        PATH: 'relative/bin::/opt/git/bin:/usr/bin',
        HOME: '/home/u',
        GIT_DIR: '/x',
        EDITOR: 'vi',
      },
    });
    const fs = new InMemoryFileSystem();
    fs.seed({
      '/opt/git/bin/git': 'bin',
      '/usr/bin/git': 'bin',
      '/home/u/relative/bin/git': 'bin',
    });
    const spawner = new FakeProcessSpawner();
    versionOf(spawner, '/opt/git/bin/git', 'git version 2.43.0\n');
    const inst = unwrap(await locator(env, fs, spawner).locate());
    expect(inst.executable).toBe('/opt/git/bin/git');
    expect(inst.version).toEqual({ major: 2, minor: 43, patch: 0, raw: '2.43.0' });
    expect(inst.capabilities).toMatchObject({
      aheadBehindFormat: true,
      reftable: false,
      fsmonitorBuiltin: false,
      executable: '/opt/git/bin/git',
    });
    expect(inst.env).toEqual({ PATH: 'relative/bin::/opt/git/bin:/usr/bin', HOME: '/home/u' });
    expect(inst.platform).toBe('linux');
    const probe = spawner.calls[0]?.spec;
    expect(probe?.env['GIT_DIR']).toBeUndefined();
    expect(probe?.env['LC_ALL']).toBe('C');
    expect(probe?.stdin).toBe('ignore');
  });

  it('keeps GNUPGHOME and GIT_SSH_COMMAND; GIT_TRACE* only with the trace opt-in', async () => {
    const vars = {
      PATH: '/usr/bin',
      GNUPGHOME: '/home/u/.gnupg-work',
      GIT_SSH_COMMAND: 'ssh -o BatchMode=yes',
      GIT_TRACE: '/tmp/trace.log',
      GIT_TRACE_REDACT: '0',
    };
    const fs = new InMemoryFileSystem();
    fs.seed({ '/usr/bin/git': 'bin' });
    const plainSpawner = new FakeProcessSpawner();
    versionOf(plainSpawner, '/usr/bin/git', 'git version 2.43.0\n');
    const env = new FakeEnv({ platform: 'linux', vars });
    const plain = unwrap(await locator(env, fs, plainSpawner).locate());
    expect(plain.env).toEqual({
      PATH: '/usr/bin',
      GNUPGHOME: '/home/u/.gnupg-work',
      GIT_SSH_COMMAND: 'ssh -o BatchMode=yes',
    });
    expect(plain.envPolicy).toBeUndefined();
    expect(plainSpawner.calls[0]?.spec.env['GIT_TRACE']).toBeUndefined();

    const traceSpawner = new FakeProcessSpawner();
    versionOf(traceSpawner, '/usr/bin/git', 'git version 2.43.0\n');
    const traced = unwrap(
      await new GitLocator({
        env,
        fs,
        spawner: traceSpawner,
        logger: new RecordingLogger(),
        envPolicy: { inheritTrace: true },
      }).locate(),
    );
    expect(traced.env['GIT_TRACE']).toBe('/tmp/trace.log');
    expect(traced.env['GIT_TRACE_REDACT']).toBeUndefined();
    expect(traced.envPolicy).toEqual({ inheritTrace: true });
    expect(traceSpawner.calls[0]?.spec.env).toMatchObject({
      GIT_TRACE: '/tmp/trace.log',
      GIT_TRACE_REDACT: '1',
    });
  });

  it('skips directories, missing files and broken candidates', async () => {
    const env = new FakeEnv({ vars: { PATH: '/a:/b:/c:/d' } });
    const fs = new InMemoryFileSystem();
    fs.seedDir('/a/git');
    fs.seed({ '/b/git': 'x', '/c/git': 'x', '/d/git': 'x' });
    const spawner = new FakeProcessSpawner();
    versionOf(spawner, '/b/git', '', 126);
    versionOf(spawner, '/c/git', 'not git at all\n');
    versionOf(spawner, '/d/git', 'git version 2.44.1\n');
    expect(unwrap(await locator(env, fs, spawner).locate()).executable).toBe('/d/git');
  });

  it('prefers a newer git elsewhere over a too old one, and reports a too old one alone', async () => {
    const env = new FakeEnv({ vars: { PATH: '/old' } });
    const fs = new InMemoryFileSystem();
    fs.seed({ '/old/git': 'x', '/usr/local/bin/git': 'x' });
    const spawner = new FakeProcessSpawner();
    versionOf(spawner, '/old/git', 'git version 2.25.1\n');
    versionOf(spawner, '/usr/local/bin/git', 'git version 2.39.0\n');
    expect(unwrap(await locator(env, fs, spawner).locate()).executable).toBe('/usr/local/bin/git');

    const fs2 = new InMemoryFileSystem();
    fs2.seed({ '/old/git': 'x' });
    const spawner2 = new FakeProcessSpawner();
    versionOf(spawner2, '/old/git', 'git version 2.38.9\n');
    const e = unwrapErr(await locator(env, fs2, spawner2).locate());
    expect(e.code).toBe('GitVersionUnsupported');
    expect(e.details).toMatchObject({ path: '/old/git', gitVersion: '2.38.9' });
  });

  it('uses only the preferred path when one is given', async () => {
    const env = new FakeEnv({ vars: { PATH: '/usr/bin' } });
    const fs = new InMemoryFileSystem();
    fs.seed({ '/usr/bin/git': 'x', '/custom/git': 'x' });
    const spawner = new FakeProcessSpawner();
    versionOf(spawner, '/custom/git', 'git version 2.47.0\n');
    expect(unwrap(await locator(env, fs, spawner).locate('/custom/git')).executable).toBe(
      '/custom/git',
    );
    const e = unwrapErr(await locator(env, fs, spawner).locate('/missing/git'));
    expect(e.code).toBe('GitNotFound');
    expect(e.details['searched']).toEqual(['/missing/git']);
  });

  it('reports GitNotFound with every searched candidate', async () => {
    const env = new FakeEnv({ vars: { PATH: '/a' } });
    const e = unwrapErr(
      await locator(env, new InMemoryFileSystem(), new FakeProcessSpawner()).locate(),
    );
    expect(e.code).toBe('GitNotFound');
    expect(e.details['searched']).toEqual(['/a/git', ...wellKnownGitPaths(env)]);
  });

  it('finds git.exe on Windows PATH and in Program Files, case-insensitively', async () => {
    const env = new FakeEnv({
      platform: 'win32',
      vars: {
        Path: '"C:\\Tools\\Git\\cmd";relative',
        ProgramFiles: 'C:\\Program Files',
        SystemRoot: 'C:\\Windows',
      },
    });
    const fs = new InMemoryFileSystem({ windows: true });
    fs.seed({ 'C:\\Program Files\\Git\\cmd\\git.exe': 'x' });
    const spawner = new FakeProcessSpawner();
    versionOf(spawner, 'C:\\Program Files\\Git\\cmd\\git.exe', 'git version 2.45.1.windows.1\n');
    const inst = unwrap(await locator(env, fs, spawner).locate());
    expect(inst.executable).toBe('C:\\Program Files\\Git\\cmd\\git.exe');
    expect(inst.version.raw).toBe('2.45.1.windows.1');
    expect(inst.capabilities).toMatchObject({ reftable: true, fsmonitorBuiltin: true });
    expect(inst.env).toEqual({ Path: '"C:\\Tools\\Git\\cmd";relative', SystemRoot: 'C:\\Windows' });
    // PATH entry first (quoted), then well-known locations, without duplicates.
    const searched = unwrapErr(
      await locator(env, new InMemoryFileSystem({ windows: true }), spawner).locate(),
    ).details['searched'];
    expect(searched).toEqual([
      'C:\\Tools\\Git\\cmd\\git.exe',
      'C:\\Program Files\\Git\\cmd\\git.exe',
      'C:\\Program Files\\Git\\bin\\git.exe',
    ]);
  });

  it('finds Homebrew git on macOS before the xcode-select shim', async () => {
    const env = new FakeEnv({ platform: 'darwin', vars: { PATH: '/usr/bin:/bin' } });
    const fs = new InMemoryFileSystem();
    fs.seed({ '/usr/bin/git': 'shim', '/opt/homebrew/bin/git': 'x' });
    const spawner = new FakeProcessSpawner();
    versionOf(spawner, '/opt/homebrew/bin/git', 'git version 2.47.1\n');
    const inst = unwrap(await locator(env, fs, spawner).locate());
    expect(inst.executable).toBe('/opt/homebrew/bin/git');
    expect(inst.capabilities.fsmonitorBuiltin).toBe(true);
    const fs2 = new InMemoryFileSystem();
    fs2.seed({ '/usr/bin/git': 'x' });
    versionOf(spawner, '/usr/bin/git', 'git version 2.39.3 (Apple Git-145)\n');
    const apple = unwrap(await locator(env, fs2, spawner).locate());
    expect(apple.version).toMatchObject({
      major: 2,
      minor: 39,
      patch: 3,
      raw: '2.39.3 (Apple Git-145)',
    });
  });

  it('honours cancellation and the probe deadline', async () => {
    const env = new FakeEnv({ vars: { PATH: '/a' } });
    const fs = new InMemoryFileSystem();
    fs.seed({ '/a/git': 'x' });
    expect(
      unwrapErr(
        await locator(env, fs, new FakeProcessSpawner()).locate(undefined, {
          signal: AbortSignal.abort(),
        }),
      ).code,
    ).toBe('Cancelled');
    const spawner = new FakeProcessSpawner();
    spawner.on(['--version']).signal('SIGKILL');
    expect(
      unwrapErr(await locator(env, fs, spawner).locate(undefined, { timeoutMs: 5 })).code,
    ).toBe('Timeout');
    const fs3 = new InMemoryFileSystem();
    fs3.seed({ '/a/git': 'x' });
    fs3.failNext('stat', 'Cancelled');
    expect(unwrapErr(await locator(env, fs3, new FakeProcessSpawner()).locate()).code).toBe(
      'Cancelled',
    );
  });

  it('treats a spawn failure as a missing candidate', async () => {
    const env = new FakeEnv({ vars: { PATH: '/a' } });
    const fs = new InMemoryFileSystem();
    fs.seed({ '/a/git': 'x' });
    const spawner = new FakeProcessSpawner();
    spawner.on(['--version']).spawnError('NotFound');
    expect(unwrapErr(await locator(env, fs, spawner).locate()).code).toBe('GitNotFound');
    const spawner2 = new FakeProcessSpawner();
    spawner2.on(['--version']).spawnError('Io');
    expect(unwrapErr(await locator(env, fs, spawner2).locate()).code).toBe('GitNotFound');
  });
});

/** A minimal commit-graph file with the given chunk ids. */
function commitGraph(
  ids: readonly string[],
  o: { magic?: string; version?: number } = {},
): Uint8Array {
  const out = new Uint8Array(8 + (ids.length + 1) * 12);
  const magic = o.magic ?? 'CGPH';
  for (let i = 0; i < 4; i++) out[i] = magic.charCodeAt(i);
  out[4] = o.version ?? 1;
  out[5] = 1;
  out[6] = ids.length;
  ids.forEach((id, k) => {
    for (let i = 0; i < 4; i++) out[8 + k * 12 + i] = id.charCodeAt(i);
  });
  return out;
}

const repo: RepositoryInfo = {
  id: unsafeRepoId('r'),
  worktree: unsafeRepoPath('/w'),
  gitDir: unsafeRepoPath('/w/.git'),
  commonDir: unsafeRepoPath('/w/.git'),
  isBare: false,
  isShallow: false,
  objectFormat: 'sha1',
};

function probeSetup(format = 'sha1\n'): {
  spawner: FakeProcessSpawner;
  fs: InMemoryFileSystem;
  loc: GitLocator;
} {
  const spawner = new FakeProcessSpawner();
  spawner.on(['rev-parse', '--show-object-format']).stdout(format).exit(0);
  const fs = new InMemoryFileSystem();
  fs.seedDir('/w/.git/objects/info');
  return { spawner, fs, loc: locator(new FakeEnv(), fs, spawner) };
}

describe('GitLocator.probeRepo', () => {
  const inst = fakeInstallation();

  it('detects sha256, commit-graph with Bloom filters, reftable and shallow', async () => {
    const { fs, loc, spawner } = probeSetup('sha256\n');
    fs.seed({
      '/w/.git/objects/info/commit-graph': commitGraph(['OIDF', 'OIDL', 'CDAT', 'BIDX', 'BDAT']),
      '/w/.git/reftable/tables.list': 'x',
      '/w/.git/shallow': 'abc',
    });
    expect(unwrap(await loc.probeRepo(inst, repo))).toEqual({
      objectFormat: 'sha256',
      hasCommitGraph: true,
      changedPathsBloom: true,
      refFormat: 'reftable',
      isShallow: true,
    });
    const call = spawner.calls[0]?.spec;
    expect(call?.cwd).toBe('/w');
    expect(call?.env['GIT_OPTIONAL_LOCKS']).toBe('0');
  });

  it('reports a plain repository without a commit-graph', async () => {
    const { loc } = probeSetup();
    expect(unwrap(await loc.probeRepo(inst, repo))).toEqual({
      objectFormat: 'sha1',
      hasCommitGraph: false,
      changedPathsBloom: false,
      refFormat: 'files',
      isShallow: false,
    });
  });

  it('reads the tip of a split commit-graph chain', async () => {
    const { fs, loc } = probeSetup();
    const a = 'a'.repeat(40);
    const b = 'b'.repeat(40);
    fs.seed({
      '/w/.git/objects/info/commit-graphs/commit-graph-chain': `${a}\n${b}\n`,
      [`/w/.git/objects/info/commit-graphs/graph-${a}.graph`]: commitGraph(['OIDF', 'CDAT']),
      [`/w/.git/objects/info/commit-graphs/graph-${b}.graph`]: commitGraph([
        'OIDF',
        'CDAT',
        'BIDX',
        'BDAT',
      ]),
    });
    expect(unwrap(await loc.probeRepo(inst, repo))).toMatchObject({
      hasCommitGraph: true,
      changedPathsBloom: true,
    });
  });

  it('a commit-graph without Bloom chunks, a malformed one, a huge one', async () => {
    const one = probeSetup();
    one.fs.seed({ '/w/.git/objects/info/commit-graph': commitGraph(['OIDF', 'CDAT']) });
    expect(unwrap(await one.loc.probeRepo(inst, repo))).toMatchObject({
      hasCommitGraph: true,
      changedPathsBloom: false,
    });

    const two = probeSetup();
    two.fs.seed({ '/w/.git/objects/info/commit-graph': commitGraph(['BIDX'], { magic: 'XXXX' }) });
    expect(unwrap(await two.loc.probeRepo(inst, repo))).toMatchObject({ hasCommitGraph: false });

    const three = probeSetup();
    three.fs.seed({
      '/w/.git/objects/info/commit-graph': new Uint8Array(maxCommitGraphProbeBytes + 1),
    });
    expect(unwrap(await three.loc.probeRepo(inst, repo))).toMatchObject({
      hasCommitGraph: true,
      changedPathsBloom: false,
    });

    const four = probeSetup();
    four.fs.seed({ '/w/.git/objects/info/commit-graph': commitGraph(['BIDX', 'BDAT']) });
    four.fs.failNext('readFile', 'Io');
    expect(unwrap(await four.loc.probeRepo(inst, repo))).toMatchObject({
      hasCommitGraph: true,
      changedPathsBloom: false,
    });
  });

  it('maps probe failures', async () => {
    const spawner = new FakeProcessSpawner();
    spawner
      .on(['rev-parse'])
      .stderr('fatal: not a git repository (or any of the parent directories): .git\n')
      .exit(128);
    spawner.on(['rev-parse']).stderr('fatal: something else\n').exit(128);
    spawner.on(['rev-parse']).spawnError('NotFound');
    const loc = locator(new FakeEnv(), new InMemoryFileSystem(), spawner);
    const e = unwrapErr(await loc.probeRepo(inst, repo));
    expect(e.code).toBe('NotARepository');
    expect(e.details.path).toBe('/w/.git');
    expect(unwrapErr(await loc.probeRepo(inst, repo)).code).toBe('GitFailed');
    expect(unwrapErr(await loc.probeRepo(inst, repo)).code).toBe('GitNotFound');
    expect(unwrapErr(await loc.probeRepo(inst, repo, { signal: AbortSignal.abort() })).code).toBe(
      'Cancelled',
    );
  });
});

describe('version and capability helpers', () => {
  it('parses git version lines', () => {
    expect(unwrap(parseGitVersion('git version 2.43.0'))).toMatchObject({
      major: 2,
      minor: 43,
      patch: 0,
    });
    expect(unwrap(parseGitVersion('git version 2.44.0.rc1\n'))).toMatchObject({
      patch: 0,
      raw: '2.44.0.rc1',
    });
    expect(unwrap(parseGitVersion('git version 3.0\r\nmore'))).toMatchObject({
      major: 3,
      minor: 0,
      patch: 0,
      raw: '3.0',
    });
    for (const bad of [
      '',
      'git version',
      'hub version 2.0.0',
      'git version x.y',
      'version 2.43.0',
    ]) {
      expect(unwrapErr(parseGitVersion(bad)).code).toBe('ParseError');
    }
  });

  it('compares versions', () => {
    const v = (s: string) => unwrap(parseGitVersion(`git version ${s}`));
    expect(compareGitVersions(v('2.39.0'), v('2.39.1'))).toBeLessThan(0);
    expect(compareGitVersions(v('2.40.0'), v('2.39.9'))).toBeGreaterThan(0);
    expect(compareGitVersions(v('3.0.0'), v('2.99.99'))).toBeGreaterThan(0);
    expect(gitAtLeast(v('2.41.0'), 2, 41)).toBe(true);
    expect(gitAtLeast(v('2.40.9'), 2, 41)).toBe(false);
  });

  it('derives capabilities from version and platform', () => {
    const v = (s: string) => unwrap(parseGitVersion(`git version ${s}`));
    expect(capabilitiesFor(v('2.40.0'), '/g', 'linux')).toMatchObject({
      aheadBehindFormat: false,
      reftable: false,
      fsmonitorBuiltin: false,
      sparseCone: true,
    });
    expect(capabilitiesFor(v('2.45.0'), '/g', 'win32')).toMatchObject({
      aheadBehindFormat: true,
      reftable: true,
      fsmonitorBuiltin: true,
    });
  });

  it('lists well-known install paths per platform', () => {
    expect(wellKnownGitPaths(new FakeEnv({ platform: 'linux' }))).toContain('/usr/bin/git');
    const mac = wellKnownGitPaths(new FakeEnv({ platform: 'darwin' }));
    expect(mac.indexOf('/opt/homebrew/bin/git')).toBeLessThan(mac.indexOf('/usr/bin/git'));
    const win = wellKnownGitPaths(
      new FakeEnv({
        platform: 'win32',
        vars: { ProgramFiles: 'D:\\PF', LOCALAPPDATA: 'C:\\Users\\me\\AppData\\Local' },
      }),
    );
    expect(win).toContain('D:\\PF\\Git\\cmd\\git.exe');
    expect(win).toContain('C:\\Users\\me\\AppData\\Local\\Programs\\Git\\cmd\\git.exe');
    expect(win[win.length - 1]).toBe('C:\\Program Files\\Git\\cmd\\git.exe');
  });

  it('reads commit-graph chunk tables', () => {
    expect(unwrap(commitGraphChunkIds(commitGraph(['OIDF', 'BDAT'])))).toEqual(['OIDF', 'BDAT']);
    expect(unwrapErr(commitGraphChunkIds(new Uint8Array(3))).code).toBe('ParseError');
    expect(unwrapErr(commitGraphChunkIds(commitGraph([], { version: 2 }))).code).toBe('ParseError');
    expect(unwrapErr(commitGraphChunkIds(commitGraph(['OIDF']).subarray(0, 12))).code).toBe(
      'ParseError',
    );
  });
});
