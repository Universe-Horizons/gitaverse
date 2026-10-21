/**
 * Specification pattern for search filters: small composable predicates over entries.
 */
import type { RepoId } from '@git-averse/domain';

import type { SearchEntry, SearchKind, Spec } from './types.js';

export type { Spec } from './types.js';

/** Builds a specification from a function. */
export function spec<T>(fn: (candidate: T) => boolean): Spec<T> {
  return { isSatisfiedBy: fn };
}

/** Satisfied when every specification is (vacuously true for none). */
export function and<T>(...specs: readonly Spec<T>[]): Spec<T> {
  return spec((c) => specs.every((s) => s.isSatisfiedBy(c)));
}

/** Satisfied when some specification is (false for none). */
export function or<T>(...specs: readonly Spec<T>[]): Spec<T> {
  return spec((c) => specs.some((s) => s.isSatisfiedBy(c)));
}

/** Satisfied when `s` is not. */
export function not<T>(s: Spec<T>): Spec<T> {
  return spec((c) => !s.isSatisfiedBy(c));
}

/** Entries of one of `kinds`. */
export function kindIs(...kinds: readonly SearchKind[]): Spec<SearchEntry> {
  const set = new Set<SearchKind>(kinds);
  return spec((e) => set.has(e.kind));
}

/** Entries of repository `id`, or not tied to a repository. */
export function inRepoOrGlobal(id: RepoId): Spec<SearchEntry> {
  return spec((e) => e.repo === undefined || e.repo === id);
}

/** Entries whose id starts with `prefix` (for example files under a directory). */
export function idStartsWith(prefix: string): Spec<SearchEntry> {
  return spec((e) => e.id.startsWith(prefix));
}
