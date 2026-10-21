import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { cquotePath } from '@git-averse/git-cli-parsers';
import { arb } from '@git-averse/testing';

import { fakeStack } from './__fixtures__/fake-stack.js';
import { parseVerifyOutput } from './commit.js';
import { parseCleanOutput } from './working-tree.js';

const enc = new TextEncoder();

describe('parseCleanOutput', () => {
  it('round-trips any path through git C quoting (property)', () => {
    fc.assert(
      fc.property(arb.repoRelativePath(), (p) => {
        expect(parseCleanOutput(enc.encode(`Removing ${cquotePath(p)}\n`))).toEqual([p]);
      }),
    );
  });
});

describe('parseVerifyOutput', () => {
  it('never throws and BADSIG always wins (property)', () => {
    fc.assert(
      fc.property(fc.string(), fc.integer({ min: 0, max: 255 }), (noise, exit) => {
        expect(() => parseVerifyOutput(exit, noise)).not.toThrow();
        const withBad = `${noise}\n[GNUPG:] BADSIG K X\n[GNUPG:] GOODSIG K X\n`;
        expect(parseVerifyOutput(exit, withBad)?.state).toBe('bad');
      }),
    );
  });
});

describe('BranchCli argv', () => {
  it('passes any valid branch name after --end-of-options (property)', async () => {
    await fc.assert(
      fc.asyncProperty(arb.branchName, async (name) => {
        const s = fakeStack();
        s.spawner.on(['branch']).exit(0);
        await s.engine.branch.delete(s.repo, { name });
        const argv = s.argvs()[0] ?? [];
        const eoo = argv.indexOf('--end-of-options');
        expect(eoo).toBeGreaterThan(0);
        expect(argv.slice(eoo + 1)).toEqual([name.slice('refs/heads/'.length)]);
      }),
      { numRuns: 50 },
    );
  });
});

describe('RefUpdateCli argv', () => {
  it('places any CAS pair after --end-of-options (property)', async () => {
    await fc.assert(
      fc.asyncProperty(
        arb.refName,
        arb.oid(),
        arb.oid(),
        fc.string(),
        async (name, n, old, reason) => {
          const s = fakeStack();
          s.spawner.on(['update-ref']).exit(0);
          const r = await s.engine.refUpdate.update(s.repo, name, n, old, `r ${reason}`);
          if (!r.ok) {
            // Only NUL in the reason is refused (by the builder).
            expect(reason.includes('\0')).toBe(true);
            return;
          }
          const argv = s.argvs()[0] ?? [];
          const eoo = argv.indexOf('--end-of-options');
          expect(argv.slice(eoo + 1)).toEqual([name, n, old]);
          expect(argv[eoo - 1]?.includes('\n')).toBe(false);
        },
      ),
      { numRuns: 60 },
    );
  });
});
