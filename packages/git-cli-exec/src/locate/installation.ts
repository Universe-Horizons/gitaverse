/**
 * A located git installation, its version and capabilities (architecture.md §11, ADR-0002:
 * minimum git 2.39).
 */
import { AppError, err, ok, type Result } from '@git-averse/kernel';
import type { GitCapabilities, GitVersion, Platform } from '@git-averse/ports';

import type { EnvPolicy } from '../command/env.js';

/** The oldest git the core supports. */
export const minimumGitVersion: GitVersion = Object.freeze({
  major: 2,
  minor: 39,
  patch: 0,
  raw: '2.39.0',
});

/** A git executable the core can run. Immutable. */
export interface GitInstallation {
  /** Absolute path of the executable. */
  readonly executable: string;
  readonly version: GitVersion;
  readonly capabilities: GitCapabilities;
  /**
   * Additive: the inherited environment a child may see, already filtered through the
   * allowlist (`filterInheritedEnv`). The builder adds pinned variables and extras to it.
   */
  readonly env: Readonly<Record<string, string>>;
  /** Additive: the host platform (environment names are case-insensitive on Windows). */
  readonly platform: Platform;
  /**
   * Additive: how `env` was filtered (the builder re-applies it and pins `traceEnv` when the
   * trace opt-in is on). Absent: the default policy (no `GIT_TRACE*`).
   */
  readonly envPolicy?: EnvPolicy;
}

/** Per-repository facts probed by `GitLocator.probeRepo`. */
export interface RepoCapabilities {
  readonly objectFormat: 'sha1' | 'sha256';
  /** A commit-graph file or chain exists under `objects/info`. */
  readonly hasCommitGraph: boolean;
  /** The (tip) commit-graph carries changed-path Bloom filters (`BIDX`/`BDAT` chunks). */
  readonly changedPathsBloom: boolean;
  /** Reference storage backend. */
  readonly refFormat: 'files' | 'reftable';
  /** The repository is shallow (`shallow` file present). */
  readonly isShallow: boolean;
}

const versionPattern = /^git version (\d+)\.(\d+)(?:\.(\d+))?(\S*)(.*)$/;

/**
 * Parses the first line of `git --version` output, e.g. `git version 2.43.0`,
 * `git version 2.39.3 (Apple Git-145)`, `git version 2.45.1.windows.1`, `git version 2.44.0.rc1`.
 *
 * @returns Err with `ParseError` when the text is not a git version line.
 */
export function parseGitVersion(output: string): Result<GitVersion> {
  const line = (output.split(/\r?\n/, 1)[0] ?? '').trim();
  const m = versionPattern.exec(line);
  if (m === null) {
    return err(
      AppError.create({
        code: 'ParseError',
        message: {
          key: 'error.git.versionParse',
          fallback: 'Cannot read the git version from "{text}".',
          params: { text: line.slice(0, 200) },
        },
      }),
    );
  }
  const major = Number(m[1]);
  const minor = Number(m[2]);
  const patch = m[3] === undefined ? 0 : Number(m[3]);
  const raw = line.slice('git version '.length).trim();
  return ok(Object.freeze({ major, minor, patch, raw }));
}

/** Orders two versions by `major.minor.patch` (negative when `a < b`). */
export function compareGitVersions(
  a: Pick<GitVersion, 'major' | 'minor' | 'patch'>,
  b: Pick<GitVersion, 'major' | 'minor' | 'patch'>,
): number {
  return a.major - b.major || a.minor - b.minor || a.patch - b.patch;
}

/** True when `v >= major.minor.patch`. */
export function gitAtLeast(
  v: Pick<GitVersion, 'major' | 'minor' | 'patch'>,
  major: number,
  minor: number,
  patch = 0,
): boolean {
  return compareGitVersions(v, { major, minor, patch }) >= 0;
}

/** Capability set of a git version on a platform (static facts only; no repository probes). */
export function capabilitiesFor(
  version: GitVersion,
  executable: string,
  platform: Platform,
): GitCapabilities {
  return Object.freeze({
    version,
    // %(ahead-behind:<ref>) in for-each-ref needs git 2.41.
    aheadBehindFormat: gitAtLeast(version, 2, 41),
    // --ref-format=reftable needs git 2.45.
    reftable: gitAtLeast(version, 2, 45),
    // The built-in fsmonitor daemon exists on Windows and macOS since git 2.36.
    fsmonitorBuiltin: platform !== 'linux' && gitAtLeast(version, 2, 36),
    // Cone-mode sparse checkout is stable since 2.27 (below our minimum, kept for completeness).
    sparseCone: gitAtLeast(version, 2, 27),
    executable,
  });
}
