import { describe, expect, it } from 'vitest';

import { capabilitiesFor, parseGitVersion, type GitInstallation } from '@git-averse/git-cli-exec';
import { AppError } from '@git-averse/kernel';
import { FakeEnv, FakeFileWatcher, InMemoryFileSystem } from '@git-averse/testing';

import { must } from './__fixtures__/helpers.js';
import { defaultCoreLimits } from './config.js';
import { doctorChecks, type DoctorInputs } from './doctor.js';

function installation(raw = '2.43.0', executable = '/usr/bin/git'): GitInstallation {
  const version = must(parseGitVersion(`git version ${raw}`));
  return {
    executable,
    version,
    capabilities: capabilitiesFor(version, executable, 'linux'),
    env: {},
    platform: 'linux',
  };
}

function inputs(over: Partial<DoctorInputs> = {}): DoctorInputs {
  const env = new FakeEnv({ cpuCount: 8 });
  return {
    installation: installation(),
    limits: defaultCoreLimits(env),
    watcher: new FakeFileWatcher({ backend: 'parcel' }),
    env,
    fs: new InMemoryFileSystem(),
    appDataDir: '/home/test/.config/git-averse',
    ...over,
  };
}

describe('doctorChecks', () => {
  it('reports git, scheduler, watcher, platform and app data, in that order', async () => {
    const checks = must(await doctorChecks(inputs()));
    expect(checks.map((c) => c.id)).toEqual(['git', 'scheduler', 'watcher', 'platform', 'appData']);
    expect(checks.every((c) => c.ok)).toBe(true);
  });

  it('git: path, version and capabilities', async () => {
    const [git] = must(
      await doctorChecks(inputs({ installation: installation('2.45.2', '/opt/g/git') })),
    );
    expect(git?.message.params).toEqual({ version: '2.45.2', executable: '/opt/g/git' });
    expect(git?.details).toMatchObject({
      executable: '/opt/g/git',
      version: '2.45.2',
      capabilities: { aheadBehindFormat: true, reftable: true },
    });
  });

  it('scheduler defaults come from the limits', async () => {
    const limits = {
      ...defaultCoreLimits(new FakeEnv()),
      maxConcurrentGit: 5,
      reservedInteractive: 2,
    };
    const c = must(await doctorChecks(inputs({ limits }))).find((x) => x.id === 'scheduler');
    expect(c?.details).toMatchObject({ maxConcurrent: 5, reservedInteractive: 2 });
    expect(c?.message.params).toEqual({ maxConcurrent: 5, reserved: 2 });
  });

  it('watcher: the backend, and a failing check for none', async () => {
    for (const backend of ['parcel', 'fs'] as const) {
      const w = must(await doctorChecks(inputs({ watcher: new FakeFileWatcher({ backend }) })));
      expect(w.find((c) => c.id === 'watcher')).toMatchObject({ ok: true, details: { backend } });
    }
    const none = must(
      await doctorChecks(inputs({ watcher: new FakeFileWatcher({ backend: 'none' }) })),
    );
    expect(none.find((c) => c.id === 'watcher')?.ok).toBe(false);
  });

  it('platform and CPU count', async () => {
    const env = new FakeEnv({ platform: 'win32', cpuCount: 12 });
    const c = must(await doctorChecks(inputs({ env }))).find((x) => x.id === 'platform');
    expect(c?.details).toEqual({ platform: 'win32', cpuCount: 12 });
  });

  it('app data: missing is fine (created on first use), a directory exists, a file is a failure', async () => {
    const fs = new InMemoryFileSystem();
    const missing = must(await doctorChecks(inputs({ fs }))).find((c) => c.id === 'appData');
    expect(missing).toMatchObject({ ok: true, details: { exists: false } });
    expect(missing?.message.params?.['state']).toContain('created on first use');
    fs.seedDir('/home/test/.config/git-averse');
    const dir = must(await doctorChecks(inputs({ fs }))).find((c) => c.id === 'appData');
    expect(dir).toMatchObject({ ok: true, details: { exists: true } });
    expect(dir?.message.params?.['state']).toBe('');
    const file = new InMemoryFileSystem();
    file.seed({ '/home/test/.config/git-averse': 'not a dir' });
    expect(must(await doctorChecks(inputs({ fs: file }))).find((c) => c.id === 'appData')?.ok).toBe(
      false,
    );
  });

  it('a stat error is a failing check, not an Err', async () => {
    const fs = new InMemoryFileSystem();
    fs.failNext('stat', AppError.create({ code: 'Io', message: { key: 'k', fallback: 'denied' } }));
    const c = must(await doctorChecks(inputs({ fs }))).find((x) => x.id === 'appData');
    expect(c?.ok).toBe(false);
    expect(c?.details).toMatchObject({ exists: false });
  });
});
