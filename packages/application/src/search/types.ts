/**
 * Data types of the search index: what is indexed ({@link SearchEntry}), what a query returns
 * ({@link SearchHit}) and the providers that feed the index (Registry of {@link SearchProvider}).
 */
import type { ChangeArea, RepoId } from '@git-averse/domain';
import type { AsyncResult, CallOptions, Release } from '@git-averse/kernel';

import type { QuerySession } from '../queries/index.js';

import type { MatchRange } from './fuzzy.js';

/**
 * What can be searched, in the default tie-break order of equally scored hits (commands before
 * branches before files, ...).
 */
export const searchKinds = [
  'command',
  'branch',
  'tag',
  'repo',
  'worktree',
  'file',
  'profile',
  'setting',
] as const;
export type SearchKind = (typeof searchKinds)[number];

/** One indexed item. Plain data; `id` is unique within its kind and repository. */
export interface SearchEntry {
  readonly kind: SearchKind;
  /** Stable identity the host acts on (a ref name, a path, a command type, a setting key). */
  readonly id: string;
  /** What is matched first and shown. */
  readonly label: string;
  /** Secondary text (a path, a category); matched with a penalty after the label. */
  readonly detail?: string;
  /** Extra search words that are not shown. */
  readonly keywords?: readonly string[];
  /** The repository of a repository-scoped entry (filled by the index). */
  readonly repo?: RepoId;
}

/** A matched entry. `ranges` are code unit ranges of `label` for highlighting. */
export interface SearchHit extends SearchEntry {
  readonly score: number;
  readonly ranges: readonly MatchRange[];
}

/** A predicate that can be combined with `and`, `or` and `not` (see `spec.ts`). */
export interface Spec<T> {
  isSatisfiedBy(candidate: T): boolean;
}

/** Options of `SearchIndex.query`. */
export interface SearchQueryOptions {
  /** Only these kinds (default: all). */
  readonly kinds?: readonly SearchKind[];
  /** Most hits returned (default 50, at most 1000). */
  readonly limit?: number;
  /** Context: repository-scoped entries of other repositories are left out. */
  readonly repo?: RepoId;
  /** An extra filter (Specification) every entry must satisfy. */
  readonly where?: Spec<SearchEntry>;
}

/** The session surface a repository-scoped provider reads. */
export type SearchSession = QuerySession;

/**
 * A source of entries of one kind (Registry: providers are registered with the index).
 *
 * - `scope: 'global'` providers list once for the whole application (commands, repositories,
 *   profiles, settings) and call `subscribe`'s callback when their data changed;
 * - `scope: 'repo'` providers list per session and are refreshed when `repo.changed` reports
 *   one of `areas`.
 */
export interface SearchProvider {
  /** Unique name; registering a second provider with the same name is a defect. */
  readonly name: string;
  readonly kind: SearchKind;
  readonly scope: 'global' | 'repo';
  /** Repository scope: areas whose change refreshes this provider's entries. */
  readonly areas?: readonly ChangeArea[] | undefined;
  /**
   * The current entries. Must honour `o.signal`. `session` is set for repository scope.
   *
   * @returns Err on failure; the index keeps the previous entries of the provider.
   */
  list(session: SearchSession | undefined, o?: CallOptions): AsyncResult<readonly SearchEntry[]>;
  /** Global scope: reports changes of the provider's data. */
  subscribe?(onChange: () => void): Release;
}
