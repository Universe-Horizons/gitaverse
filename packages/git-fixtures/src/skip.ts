import { execFileSync, spawnSync } from 'node:child_process';

import { getCurrentTest } from 'vitest/suite';

/** Parses `git version 2.43.0`, `git version 2.39.2.windows.1` or Apple's variant to `[2, 43, 0]`. */
export function parseGitVersion(output: string): readonly [number, number, number] | undefined {
  const m = /(\d+)\.(\d+)(?:\.(\d+))?/.exec(output);
  if (m?.[1] === undefined || m[2] === undefined) return undefined;
  return [Number(m[1]), Number(m[2]), Number(m[3] ?? '0')];
}

type Version = readonly [number, number, number];

function compare(a: Version, b: Version): number {
  for (let i = 0; i < 3; i++) {
    const d = (a[i] ?? 0) - (b[i] ?? 0);
    if (d !== 0) return Math.sign(d);
  }
  return 0;
}

/**
 * Tests a version against a range. A range is one or more `||` separated alternatives; each is a
 * list of space separated comparators: `>=2.39`, `>2.30.1`, `<=2.45`, `<3`, `=2.43.0`. A bare
 * version (`2.39`) means "at least". Throws on a malformed comparator.
 */
export function versionSatisfies(version: Version, range: string): boolean {
  return range.split('||').some((alt) =>
    alt
      .trim()
      .split(/[\s,]+/)
      .filter((c) => c !== '')
      .every((comparator) => {
        const m = /^(>=|<=|>|<|=)?(\d+(?:\.\d+){0,2})$/.exec(comparator);
        if (m?.[2] === undefined)
          throw new RangeError(`invalid version comparator ${JSON.stringify(comparator)}`);
        const parts = m[2].split('.').map(Number);
        const target: Version = [parts[0] ?? 0, parts[1] ?? 0, parts[2] ?? 0];
        const c = compare(version, target);
        switch (m[1] ?? '>=') {
          case '>=':
            return c >= 0;
          case '>':
            return c > 0;
          case '<=':
            return c <= 0;
          case '<':
            return c < 0;
          default:
            return c === 0;
        }
      }),
  );
}

const versionCache = new Map<string, Version | undefined>();

/** Installed git version, or undefined when git cannot be run. */
export function installedGitVersion(
  git = process.env['GIT_AVERSE_TEST_GIT'] ?? 'git',
): Version | undefined {
  if (versionCache.has(git)) return versionCache.get(git);
  let v: Version | undefined;
  try {
    v = parseGitVersion(execFileSync(git, ['--version'], { encoding: 'utf8' }));
  } catch {
    v = undefined;
  }
  versionCache.set(git, v);
  return v;
}

/** True when the installed git satisfies `range`. For `describe.skipIf(!gitSatisfies(...))`. */
export function gitSatisfies(range: string, git?: string): boolean {
  const v = installedGitVersion(git);
  return v !== undefined && versionSatisfies(v, range);
}

/** True when `process.platform` is one of `os`. */
export function isOs(...os: readonly NodeJS.Platform[]): boolean {
  return os.includes(process.platform);
}

/** True when `<name> --version` runs successfully. */
export function hasTool(name: string): boolean {
  const r = spawnSync(name, ['--version'], { stdio: 'ignore' });
  return r.error === undefined && r.status === 0;
}

function skipCurrentTest(reason: string): void {
  const test = getCurrentTest();
  if (test === undefined) {
    throw new Error(
      `${reason}; skip helpers can only skip from inside a test (use describe.skipIf with the predicates instead)`,
    );
  }
  test.context.skip(reason);
}

/** Skips the running test unless the installed git satisfies `range` (for example `>=2.39`). */
export function skipUnlessGit(range: string): void {
  if (!gitSatisfies(range)) {
    const v = installedGitVersion();
    skipCurrentTest(`requires git ${range} (found ${v === undefined ? 'none' : v.join('.')})`);
  }
}

/** Skips the running test unless the platform is one of `os`. */
export function skipUnlessOs(...os: NodeJS.Platform[]): void {
  if (!isOs(...os)) skipCurrentTest(`requires ${os.join(' or ')} (running on ${process.platform})`);
}

/** Skips the running test unless the external tool `name` (for example `gpg`) is installed. */
export function skipUnlessTool(name: string): void {
  if (!hasTool(name)) skipCurrentTest(`requires the ${name} tool`);
}
