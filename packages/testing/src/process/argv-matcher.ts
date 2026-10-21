/** Matching of spawned processes against scripted expectations. */
import type { ProcessSpec } from '@git-averse/ports';

/** One argument pattern: an exact string or a regular expression tested against the argument. */
export type ArgvToken = string | RegExp;

/** Detailed matcher: argument tokens plus optional executable and cwd constraints. */
export interface ArgvMatcherSpec {
  /** Tokens that must appear as one contiguous run of `args` (all of `args` when `exact`). */
  readonly args?: readonly ArgvToken[];
  /** Require `args` to match the tokens exactly (same length). */
  readonly exact?: boolean;
  readonly executable?: ArgvToken;
  readonly cwd?: ArgvToken;
}

/**
 * Which processes a scripted response applies to:
 *
 * - an array of tokens: they must occur as a contiguous run anywhere in `args`, so
 *   `['status', '--porcelain=v2']` matches `git -c core.quotepath=off status --porcelain=v2 -z`;
 * - an {@link ArgvMatcherSpec};
 * - a predicate over the whole spec.
 */
export type ArgvMatcher = readonly ArgvToken[] | ArgvMatcherSpec | ((spec: ProcessSpec) => boolean);

function tokenMatches(token: ArgvToken, value: string): boolean {
  if (typeof token === 'string') return token === value;
  token.lastIndex = 0;
  return token.test(value);
}

function runMatches(tokens: readonly ArgvToken[], args: readonly string[], at: number): boolean {
  for (let i = 0; i < tokens.length; i++) {
    const token = tokens[i];
    const arg = args[at + i];
    if (token === undefined || arg === undefined || !tokenMatches(token, arg)) return false;
  }
  return true;
}

/** True when `tokens` occur contiguously in `args` (or equal `args` when `exact`). */
export function argsMatch(
  tokens: readonly ArgvToken[],
  args: readonly string[],
  exact = false,
): boolean {
  if (exact) return tokens.length === args.length && runMatches(tokens, args, 0);
  if (tokens.length === 0) return true;
  for (let at = 0; at + tokens.length <= args.length; at++) {
    if (runMatches(tokens, args, at)) return true;
  }
  return false;
}

function isTokenArray(m: ArgvMatcher): m is readonly ArgvToken[] {
  return Array.isArray(m);
}

/** True when `spec` satisfies `matcher`. */
export function matchesSpec(matcher: ArgvMatcher, spec: ProcessSpec): boolean {
  if (typeof matcher === 'function') return matcher(spec);
  if (isTokenArray(matcher)) return argsMatch(matcher, spec.args);
  if (matcher.executable !== undefined && !tokenMatches(matcher.executable, spec.executable)) {
    return false;
  }
  if (
    matcher.cwd !== undefined &&
    (spec.cwd === undefined || !tokenMatches(matcher.cwd, spec.cwd))
  ) {
    return false;
  }
  return argsMatch(matcher.args ?? [], spec.args, matcher.exact === true);
}

/** Human-readable form of a matcher for failure messages. */
export function describeMatcher(matcher: ArgvMatcher): string {
  if (typeof matcher === 'function') return '<predicate>';
  const show = (tokens: readonly ArgvToken[]): string =>
    `[${tokens.map((t) => (typeof t === 'string' ? JSON.stringify(t) : String(t))).join(', ')}]`;
  if (isTokenArray(matcher)) return show(matcher);
  const parts: string[] = [];
  if (matcher.executable !== undefined) parts.push(`executable=${String(matcher.executable)}`);
  if (matcher.cwd !== undefined) parts.push(`cwd=${String(matcher.cwd)}`);
  parts.push(`${matcher.exact === true ? 'exact ' : ''}args=${show(matcher.args ?? [])}`);
  return `{ ${parts.join(', ')} }`;
}

/** `executable arg1 arg2` with JSON quoting where needed, for failure messages. */
export function describeSpec(spec: ProcessSpec): string {
  const quote = (s: string): string => (/^[\w./:=@+-]+$/.test(s) ? s : JSON.stringify(s));
  return [spec.executable, ...spec.args].map(quote).join(' ');
}
