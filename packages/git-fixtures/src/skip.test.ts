import * as fc from 'fast-check';
import { afterEach, describe, expect, it, vi } from 'vitest';

import {
  gitSatisfies,
  hasTool,
  installedGitVersion,
  isOs,
  parseGitVersion,
  skipUnlessGit,
  skipUnlessOs,
  skipUnlessTool,
  versionSatisfies,
} from './skip.js';

/**
 * Vitest's `context.skip()` marks the running test pending before it throws, so a test cannot
 * observe a real skip without itself being reported as skipped (and a permanently skipped test
 * is what the matrix job treats as a failure). The current test is therefore replaced by a
 * recorder; the real wiring (`getCurrentTest().context.skip`) is exercised by the platform skip
 * of `dispose.int.test.ts` on every non-Windows runner.
 */
const current = vi.hoisted(() => ({
  test: undefined as { context: { skip: (note?: string) => never } } | undefined,
  notes: [] as string[],
}));

vi.mock('vitest/suite', () => ({ getCurrentTest: () => current.test }));

class Skipped extends Error {}

function withRunningTest(): void {
  current.test = {
    context: {
      skip: (note) => {
        current.notes.push(note ?? '');
        throw new Skipped(note);
      },
    },
  };
}

afterEach(() => {
  current.test = undefined;
  current.notes.length = 0;
});

describe('parseGitVersion', () => {
  it.each([
    ['git version 2.43.0', [2, 43, 0]],
    ['git version 2.39.2.windows.1', [2, 39, 2]],
    ['git version 2.37.1 (Apple Git-137.1)', [2, 37, 1]],
    ['git version 2.40', [2, 40, 0]],
  ])('%s', (input, expected) => {
    expect(parseGitVersion(input)).toEqual(expected);
  });

  it('returns undefined for output without a version', () => {
    expect(parseGitVersion('command not found')).toBeUndefined();
    expect(parseGitVersion('')).toBeUndefined();
  });
});

describe('versionSatisfies', () => {
  const v = [2, 43, 0] as const;

  it.each([
    ['>=2.39', true],
    ['>=2.43.0', true],
    ['>=2.43.1', false],
    ['>2.43', false],
    ['>2.42.9', true],
    ['<=2.43', true],
    ['<2.43', false],
    ['<3', true],
    ['=2.43.0', true],
    ['=2.43.1', false],
    ['2.39', true],
    ['2.44', false],
    ['>=2.30 <2.40', false],
    ['>=2.30 <2.50', true],
    ['>=2.30, <2.50', true],
    ['<2.0 || >=2.43', true],
    ['<2.0 || >=2.44', false],
  ])('2.43.0 against %s is %s', (range, expected) => {
    expect(versionSatisfies(v, range)).toBe(expected);
  });

  it.each(['^2.39', '>=abc', '>=2.', '~1'])('rejects the malformed comparator %s', (range) => {
    expect(() => versionSatisfies(v, range)).toThrow(RangeError);
  });

  it('property: >= and < partition all versions', () => {
    const version = fc.tuple(fc.nat(50), fc.nat(50), fc.nat(50));
    fc.assert(
      fc.property(version, version, (a, b) => {
        const range = b.join('.');
        expect(versionSatisfies(a, `>=${range}`)).toBe(!versionSatisfies(a, `<${range}`));
      }),
    );
  });
});

describe('environment predicates', () => {
  it('installedGitVersion finds git and caches the result', () => {
    const v = installedGitVersion();
    expect(v).toBeDefined();
    expect(installedGitVersion()).toBe(v);
  });

  it('installedGitVersion is undefined for a missing binary', () => {
    expect(installedGitVersion('/nonexistent/git-binary')).toBeUndefined();
    expect(gitSatisfies('>=1', '/nonexistent/git-binary')).toBe(false);
  });

  it('gitSatisfies agrees with versionSatisfies', () => {
    expect(gitSatisfies('>=2.0')).toBe(true);
    expect(gitSatisfies('>=99')).toBe(false);
  });

  it('isOs matches the running platform', () => {
    expect(isOs(process.platform)).toBe(true);
    expect(isOs()).toBe(false);
  });

  it('hasTool is true for node and false for a missing tool', () => {
    expect(hasTool('node')).toBe(true);
    expect(hasTool('definitely-not-a-tool-xyz')).toBe(false);
  });
});

describe('skip helpers', () => {
  it('do nothing when the requirement is met', () => {
    withRunningTest();
    skipUnlessGit('>=2.0');
    skipUnlessOs(process.platform);
    skipUnlessTool('node');
    expect(current.notes).toEqual([]);
  });

  it('skipUnlessGit skips the running test with the range and the found version', () => {
    withRunningTest();
    expect(() => {
      skipUnlessGit('>=99');
    }).toThrow(Skipped);
    expect(current.notes).toEqual([
      `requires git >=99 (found ${installedGitVersion()?.join('.') ?? 'none'})`,
    ]);
  });

  it('skipUnlessOs skips on another platform', () => {
    withRunningTest();
    expect(() => {
      skipUnlessOs('aix', 'sunos');
    }).toThrow(Skipped);
    expect(current.notes).toEqual([`requires aix or sunos (running on ${process.platform})`]);
  });

  it('skipUnlessTool skips when the tool is missing', () => {
    withRunningTest();
    expect(() => {
      skipUnlessTool('definitely-not-a-tool-xyz');
    }).toThrow(Skipped);
    expect(current.notes).toEqual(['requires the definitely-not-a-tool-xyz tool']);
  });

  it('throw a clear error outside a running test instead of skipping silently', () => {
    expect(() => {
      skipUnlessOs('aix');
    }).toThrow(/describe\.skipIf/);
    expect(() => {
      skipUnlessGit('>=99');
    }).toThrow(/inside a test/);
    // Met requirements never need the current test.
    skipUnlessOs(process.platform);
  });
});
