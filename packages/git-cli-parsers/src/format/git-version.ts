import { ok, type Result } from '@git-averse/kernel';

import { parseFail } from '../internal/errors.js';

/**
 * A git version (`git version 2.43.0.windows.1` -> 2, 43, 0, raw `2.43.0.windows.1`).
 * Structurally identical to `GitVersion` of `@git-averse/ports` (this package may not import
 * ports).
 */
export interface GitVersion {
  readonly major: number;
  readonly minor: number;
  readonly patch: number;
  /** The full version text after `git version `. */
  readonly raw: string;
}

const versionLine = /^git version (\d{1,6})\.(\d{1,6})(?:\.(\d{1,6}))?([^\r\n]*)$/;

/**
 * Parses the output of `git --version`: `git version 2.43.0`, `git version 2.39.2 (Apple
 * Git-143)`, `git version 2.43.0.windows.1`, `git version 2.45.0.rc1`, `git version 2.40`
 * (patch 0). Leading and trailing whitespace (and a CRLF) is ignored; extra lines are not.
 *
 * @returns Err with ParseError for anything else.
 */
export function parseGitVersion(stdout: string): Result<GitVersion> {
  const m = versionLine.exec(stdout.trim());
  if (m === null) return parseFail('git --version', 'not a git version line', { near: stdout });
  const [, major = '', minor = '', patch, rest = ''] = m;
  return ok({
    major: Number(major),
    minor: Number(minor),
    patch: patch === undefined ? 0 : Number(patch),
    raw: `${major}.${minor}${patch === undefined ? '' : `.${patch}`}${rest}`.trim(),
  });
}
