import { describe, expect, it } from 'vitest';

import { defaultApiLimits } from '@git-averse/api';
import { FakeEnv } from '@git-averse/testing';

import { must, mustErr } from './__fixtures__/helpers.js';
import {
  appName,
  defaultCoreLimits,
  defaultLogLevel,
  logLevelEnvVar,
  resolveCoreConfig,
} from './config.js';

describe('resolveCoreConfig defaults', () => {
  it.each([
    ['linux', '/home/test/.config/git-averse', '/home/test/.config/git-averse/state'],
    [
      'darwin',
      '/Users/test/Library/Application Support/git-averse',
      '/Users/test/Library/Application Support/git-averse/state',
    ],
    [
      'win32',
      'C:\\Users\\test\\AppData\\Roaming\\git-averse',
      'C:\\Users\\test\\AppData\\Roaming\\git-averse\\state',
    ],
  ] as const)('app data directory on %s comes from the environment', (platform, dir, state) => {
    const c = must(resolveCoreConfig({}, new FakeEnv({ platform })));
    expect(c.appDataDir).toBe(dir);
    expect(c.stateDir).toBe(state);
  });

  it('an explicit appDataDir wins and is joined with the platform separator', () => {
    const win = must(
      resolveCoreConfig({ appDataDir: 'D:\\data dir' }, new FakeEnv({ platform: 'win32' })),
    );
    expect(win.stateDir).toBe('D:\\data dir\\state');
    const posix = must(
      resolveCoreConfig({ appDataDir: '/srv/my data' }, new FakeEnv({ platform: 'linux' })),
    );
    expect(posix.stateDir).toBe('/srv/my data/state');
  });

  it('rejects an empty appDataDir', () => {
    const e = mustErr(resolveCoreConfig({ appDataDir: '' }, new FakeEnv()));
    expect(e.code).toBe('InvalidArgument');
    expect(e.details['field']).toBe('appDataDir');
  });

  it('log level: option, then GIT_AVERSE_LOG (any case), then warn', () => {
    expect(must(resolveCoreConfig({}, new FakeEnv())).logLevel).toBe(defaultLogLevel);
    expect(defaultLogLevel).toBe('warn');
    const env = new FakeEnv({ vars: { [logLevelEnvVar]: 'DeBuG' } });
    expect(must(resolveCoreConfig({}, env)).logLevel).toBe('debug');
    expect(must(resolveCoreConfig({ logLevel: 'error' }, env)).logLevel).toBe('error');
    expect(must(resolveCoreConfig({ logLevel: 'silent' }, env)).logLevel).toBe('silent');
  });

  it('an empty GIT_AVERSE_LOG counts as unset; a bad one is an InvalidArgument', () => {
    const empty = new FakeEnv({ vars: { [logLevelEnvVar]: '' } });
    expect(must(resolveCoreConfig({}, empty)).logLevel).toBe('warn');
    const bad = mustErr(resolveCoreConfig({}, new FakeEnv({ vars: { [logLevelEnvVar]: 'loud' } })));
    expect(bad.code).toBe('InvalidArgument');
    expect(bad.details['field']).toBe(logLevelEnvVar);
    // The option is checked before the environment is even read.
    expect(
      must(
        resolveCoreConfig(
          { logLevel: 'info' },
          new FakeEnv({ vars: { [logLevelEnvVar]: 'loud' } }),
        ),
      ).logLevel,
    ).toBe('info');
  });

  it('a log level that is not one (plain JavaScript hosts) is rejected', () => {
    // A plain JavaScript host can pass anything; the type system cannot stop it.
    const input = { logLevel: 'verbose' } as unknown as Parameters<typeof resolveCoreConfig>[0];
    expect(mustErr(resolveCoreConfig(input, new FakeEnv())).details['field']).toBe('logLevel');
  });

  it('is frozen and carries the app name constant', () => {
    const c = must(resolveCoreConfig({}, new FakeEnv()));
    expect(Object.isFrozen(c)).toBe(true);
    expect(Object.isFrozen(c.limits)).toBe(true);
    expect(appName).toBe('git-averse');
  });
});

describe('limits', () => {
  it.each([
    ['linux', 1, 2, 1],
    ['linux', 2, 2, 1],
    ['linux', 4, 3, 1],
    ['linux', 8, 7, 1],
    ['linux', 64, 8, 1],
    ['darwin', 16, 8, 1],
    ['win32', 1, 2, 1],
    ['win32', 4, 2, 1],
    ['win32', 8, 4, 1],
    ['win32', 64, 4, 1],
  ] as const)('%s with %i CPUs: %i git processes, %i reserved', (platform, cpus, max, reserved) => {
    const l = defaultCoreLimits(new FakeEnv({ platform, cpuCount: cpus }));
    expect(l.maxConcurrentGit).toBe(max);
    // Two slots keep none back: one interactive request must not starve the rest.
    expect(l.reservedInteractive).toBe(max >= 3 ? reserved : 0);
    expect(l.perRepoMax).toBe(max);
    expect(l.api).toEqual(defaultApiLimits);
  });

  it('cat-file budget follows the CPU count between 2 and 8', () => {
    expect(defaultCoreLimits(new FakeEnv({ cpuCount: 1 })).maxCatFileProcesses).toBe(2);
    expect(defaultCoreLimits(new FakeEnv({ cpuCount: 4 })).maxCatFileProcesses).toBe(4);
    expect(defaultCoreLimits(new FakeEnv({ cpuCount: 128 })).maxCatFileProcesses).toBe(8);
  });

  it('partial overrides keep the other defaults, including the nested api limits', () => {
    const env = new FakeEnv({ cpuCount: 8 });
    const base = defaultCoreLimits(env);
    const c = must(
      resolveCoreConfig({ limits: { cacheBytes: 1024, api: { changedCoalesceMs: 5 } } }, env),
    );
    expect(c.limits).toEqual({
      ...base,
      cacheBytes: 1024,
      api: { ...defaultApiLimits, changedCoalesceMs: 5 },
    });
  });

  it('undefined override values do not erase defaults', () => {
    const env = new FakeEnv({ cpuCount: 8 });
    const c = must(resolveCoreConfig({ limits: { maxConcurrentGit: undefined } as never }, env));
    expect(c.limits.maxConcurrentGit).toBe(7);
  });

  it('lowering the budget alone shrinks the derived reserved slots instead of failing', () => {
    const env = new FakeEnv({ cpuCount: 8 });
    const c = must(resolveCoreConfig({ limits: { maxConcurrentGit: 1 } }, env));
    expect(c.limits.maxConcurrentGit).toBe(1);
    expect(c.limits.reservedInteractive).toBe(0);
  });

  it('an explicit reservation that does not fit is an error', () => {
    const e = mustErr(
      resolveCoreConfig({ limits: { maxConcurrentGit: 2, reservedInteractive: 2 } }, new FakeEnv()),
    );
    expect(e.details['field']).toBe('limits.reservedInteractive');
  });

  it.each([
    ['maxConcurrentGit', 0],
    ['maxConcurrentGit', 1.5],
    ['maxConcurrentGit', -3],
    ['perRepoMax', 0],
    ['maxCatFileProcesses', 0],
    ['catFilePerRepo', 0],
    ['catFileIdleMs', 0],
    ['catFileIdleMs', Number.NaN],
    ['cacheBytes', -1],
    ['cacheBytes', Number.POSITIVE_INFINITY],
    ['catFileInlineMaxBytes', 0.5],
    ['backgroundAfterMs', -1],
    ['shutdownGraceMs', -1],
    ['reservedInteractive', -1],
    ['reservedInteractive', 0.5],
  ] as const)('rejects %s = %s', (field, value) => {
    const e = mustErr(
      resolveCoreConfig({ limits: { [field]: value } }, new FakeEnv({ cpuCount: 8 })),
    );
    expect(e.code).toBe('InvalidArgument');
    expect(e.details['field']).toBe(`limits.${field}`);
  });

  it.each([
    ['maxWindowRows', 0],
    ['maxWindowRows', 1001],
    ['maxWindowRows', 1.5],
    ['progressThrottleMs', -1],
    ['changedCoalesceMs', Number.NaN],
  ] as const)('rejects api.%s = %s', (field, value) => {
    const e = mustErr(resolveCoreConfig({ limits: { api: { [field]: value } } }, new FakeEnv()));
    expect(e.details['field']).toBe(`limits.api.${field}`);
  });

  it('accepts the boundaries: 1 process, 0 reserved, 1000 rows, 0 ms', () => {
    const c = must(
      resolveCoreConfig(
        {
          limits: {
            maxConcurrentGit: 1,
            reservedInteractive: 0,
            shutdownGraceMs: 0,
            api: { maxWindowRows: 1000, progressThrottleMs: 0, changedCoalesceMs: 0 },
          },
        },
        new FakeEnv(),
      ),
    );
    expect(c.limits.shutdownGraceMs).toBe(0);
  });
});
