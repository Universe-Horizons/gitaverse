import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { FakeEnv } from '@git-averse/testing';

import { resolveCoreConfig, type CoreLimitsInput } from './config.js';

const platform = fc.constantFrom('linux', 'darwin', 'win32' as const);
const count = fc.integer({ min: 1, max: 256 });
const size = fc.integer({ min: 0, max: 2 ** 40 });

const validLimits: fc.Arbitrary<CoreLimitsInput> = fc
  .record(
    {
      maxConcurrentGit: fc.integer({ min: 1, max: 64 }),
      perRepoMax: fc.integer({ min: 1, max: 64 }),
      maxCatFileProcesses: fc.integer({ min: 1, max: 64 }),
      catFilePerRepo: fc.integer({ min: 1, max: 16 }),
      catFileIdleMs: fc.integer({ min: 1, max: 1_000_000 }),
      cacheBytes: size,
      catFileInlineMaxBytes: size,
      backgroundAfterMs: size,
      shutdownGraceMs: size,
    },
    { requiredKeys: [] },
  )
  .map((l) => l);

describe('resolveCoreConfig properties', () => {
  it('valid overrides always resolve, keep every override and satisfy reserved < max', () => {
    fc.assert(
      fc.property(platform, count, validLimits, (p, cpus, limits) => {
        const r = resolveCoreConfig({ limits }, new FakeEnv({ platform: p, cpuCount: cpus }));
        expect(r.ok).toBe(true);
        if (!r.ok) return;
        for (const [k, v] of Object.entries(limits)) {
          expect(r.value.limits[k as keyof typeof r.value.limits]).toBe(v);
        }
        expect(r.value.limits.reservedInteractive).toBeLessThan(r.value.limits.maxConcurrentGit);
        expect(r.value.limits.reservedInteractive).toBeGreaterThanOrEqual(0);
      }),
    );
  });

  it('defaults for any platform and CPU count are valid and within the documented clamps', () => {
    fc.assert(
      fc.property(platform, count, (p, cpus) => {
        const r = resolveCoreConfig({}, new FakeEnv({ platform: p, cpuCount: cpus }));
        expect(r.ok).toBe(true);
        if (!r.ok) return;
        const l = r.value.limits;
        expect(l.maxConcurrentGit).toBeGreaterThanOrEqual(2);
        expect(l.maxConcurrentGit).toBeLessThanOrEqual(p === 'win32' ? 4 : 8);
        expect(l.perRepoMax).toBeLessThanOrEqual(l.maxConcurrentGit);
        expect(l.maxCatFileProcesses).toBeGreaterThanOrEqual(2);
        expect(l.maxCatFileProcesses).toBeLessThanOrEqual(8);
      }),
    );
  });

  it('never throws, whatever the numbers are', () => {
    fc.assert(
      fc.property(fc.double({ noDefaultInfinity: false }), fc.double(), (a, b) => {
        const r = resolveCoreConfig(
          { limits: { maxConcurrentGit: a, cacheBytes: b, api: { maxWindowRows: a } } },
          new FakeEnv(),
        );
        expect(typeof r.ok).toBe('boolean');
      }),
    );
  });

  it('a non-integer or non-positive process budget is always rejected', () => {
    fc.assert(
      fc.property(
        fc.oneof(
          fc.integer({ max: 0 }),
          fc.double({ min: 1.01, max: 50 }).filter((d) => !Number.isInteger(d)),
        ),
        (n) => {
          expect(resolveCoreConfig({ limits: { maxConcurrentGit: n } }, new FakeEnv()).ok).toBe(
            false,
          );
        },
      ),
    );
  });
});
