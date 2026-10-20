import { invariant, ok, type Brand, type Result } from '@git-averse/kernel';

import { hasControlChar, invalidArgument } from './errors.js';

/** A fully qualified, validated reference name such as `refs/heads/main`. */
export type RefName = Brand<string, 'RefName'>;

/** Options for {@link parseRefName}. */
export interface ParseRefNameOptions {
  /** Allow exactly one `*` (a refspec pattern, like `git check-ref-format --refspec-pattern`). */
  readonly allowPattern?: boolean;
}

const forbiddenChars = new Set([' ', '~', '^', ':', '?', '[', '\\']);

/**
 * Returns the reason `s` is not a valid ref name, or `undefined` when it is valid.
 *
 * Implements `git check-ref-format` (git-check-ref-format(1), rules 1-9) without
 * `--allow-onelevel`, so a name needs at least one `/`. One deliberate addition: a name
 * must not start with `-`, so it can never be mistaken for an option when passed as argv.
 */
function refNameProblem(s: string, allowPattern: boolean): string | undefined {
  if (s.length === 0) return 'empty';
  if (s === '@') return 'is "@"';
  if (s.startsWith('-')) return 'starts with "-"';
  if (s.startsWith('/') || s.endsWith('/')) return 'leading or trailing "/"';
  if (s.endsWith('.')) return 'ends with "."';
  if (s.includes('..')) return 'contains ".."';
  if (s.includes('@{')) return 'contains "@{"';
  if (hasControlChar(s)) return 'contains a control character';
  let stars = 0;
  for (const ch of s) {
    if (forbiddenChars.has(ch)) return `contains "${ch}"`;
    if (ch === '*') stars += 1;
  }
  if (stars > 0 && (!allowPattern || stars > 1)) return 'contains "*"';
  const components = s.split('/');
  if (components.length < 2) return 'needs at least one "/"';
  for (const c of components) {
    if (c.length === 0) return 'empty path component';
    if (c.startsWith('.')) return 'component starts with "."';
    if (c.endsWith('.lock')) return 'component ends with ".lock"';
  }
  return undefined;
}

/**
 * Parses a ref name according to `git check-ref-format`.
 *
 * @returns Err with InvalidArgument (`details.input` holds the name) when a rule is broken.
 */
export function parseRefName(s: string, o: ParseRefNameOptions = {}): Result<RefName> {
  const problem = refNameProblem(s, o.allowPattern === true);
  if (problem !== undefined) {
    return invalidArgument('error.refName.invalid', 'Invalid reference name: {problem}.', s, {
      problem,
    });
  }
  // refNameProblem is the RefName invariant.
  return ok(s as RefName);
}

/** Test-only counterpart of {@link parseRefName}; throws on invalid input. */
export function unsafeRefName(s: string): RefName {
  const r = parseRefName(s);
  invariant(r.ok, `unsafeRefName: invalid ref name ${JSON.stringify(s)}`);
  return r.value;
}

/** Coarse classification of a ref by namespace. */
export type RefKind = 'branch' | 'remoteBranch' | 'tag' | 'stash' | 'note' | 'internal' | 'other';

/**
 * Namespaces git (and Git-Averse: the `refs/git-averse/undo` snapshot chain, ADR-0002) use for
 * their own bookkeeping; never shown as user refs.
 */
const internalPrefixes = [
  'refs/bisect/',
  'refs/replace/',
  'refs/original/',
  'refs/rewritten/',
  'refs/worktree/',
  'refs/prefetch/',
  'refs/keep-around/',
  'refs/git-averse/',
];

/** Classifies `r` by its namespace. `refs/stash` is the stash ref; `refs/remotes/**` are remote branches. */
export function refKind(r: RefName): RefKind {
  if (r === 'refs/stash') return 'stash';
  if (r.startsWith('refs/heads/')) return 'branch';
  if (r.startsWith('refs/remotes/')) return 'remoteBranch';
  if (r.startsWith('refs/tags/')) return 'tag';
  if (r.startsWith('refs/notes/')) return 'note';
  if (internalPrefixes.some((p) => r.startsWith(p))) return 'internal';
  return 'other';
}

const shortPrefixes = ['refs/heads/', 'refs/remotes/', 'refs/tags/', 'refs/notes/', 'refs/'];

/**
 * The display name of a ref: `refs/heads/main` -> `main`, `refs/remotes/origin/main` ->
 * `origin/main`, `refs/tags/v1` -> `v1`, `refs/stash` -> `stash`, other `refs/x/y` -> `x/y`.
 * A name outside `refs/` is returned unchanged.
 */
export function shortRef(r: RefName): string {
  for (const p of shortPrefixes) {
    if (r.startsWith(p) && r.length > p.length) return r.slice(p.length);
  }
  return r;
}
