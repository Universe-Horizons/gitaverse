/**
 * Search index (module M-42): the fuzzy index of the command palette over branches, tags,
 * files, commands, repositories, worktrees, profiles and settings (F-134), and the author and
 * team grouping behind the graph's author filter (F-013).
 *
 * Notes and deviations from the plan's interface sketch (implementation-plan.md, M-42), minimal:
 *
 * 1. `SearchIndex.rebuild(session?, o?)` returns `RebuildReport` (entry count and the providers
 *    that failed) instead of `void`: a failing source must not be silent, and it must not abort
 *    the others. `query(text, o)` takes `kinds`, `limit` as specified plus `repo` (context) and
 *    `where` (a Specification built with `searchSpec`: `and`, `or`, `not`, `kindIs`, ...; the
 *    type is `SearchSpec`); `SearchHit` is the entry plus `score` and the matched `ranges` of
 *    its label. Matching also normalises labels to NFC (ids are kept as given).
 * 2. Entries come from registered `SearchProvider`s (Registry). Built-ins: `branchProvider`,
 *    `tagProvider`, `fileProvider`, `commandProvider` (`CommandRegistry.list`), `repoProvider`,
 *    `worktreeProvider` and the generic `listProvider` that hosts and the owners of profiles
 *    and settings use. The engine ports have no `git ls-files`: `fileProvider` walks the tree
 *    at HEAD with `BlobPort.lsTree` (committed files only; untracked and staged-new files are
 *    not listed) and takes an injectable `list` for a faster host listing.
 * 3. Repository entries follow `repo.changed` after `rebuild(session)` or `attach(session)`;
 *    the owner calls `forget(id)` when a session closes (sessions have no close event).
 *    Worktrees and repositories are those open in the `RepositoryRegistry`.
 * 4. `AuthorIndex.groups(session)` is synchronous, as specified, so it returns what was last
 *    loaded: `refresh(session)` reads the author of every commit of all refs (at most
 *    `maxCommits`), `attach(session)` reloads on ref changes, `ingest` feeds it from a loaded
 *    graph. Groups merge spellings by e-mail ignoring case and by name ignoring case and white
 *    space; each group carries `filter` patterns for `GraphFilters.authors`. `AuthorTeam`s (user
 *    defined member lists) resolve to the union of their authors' filters (`teams`).
 * 5. Matching is per UTF-16 code unit after a length-preserving lower-casing: accents are not
 *    folded (`e` does not match `é`).
 */
export {
  AuthorIndex,
  defaultMaxAuthorCommits,
  emailKey,
  escapeRegex,
  groupAuthors,
  nameKey,
  resolveTeam,
  type AuthorGroup,
  type AuthorIndexOptions,
  type AuthorSample,
  type AuthorTeam,
  type AuthorTeamGroup,
} from './author-index.js';
export { foldText, fuzzyMatch, queryTokens, type FuzzyMatch, type MatchRange } from './fuzzy.js';
export {
  branchProvider,
  commandProvider,
  defaultMaxFiles,
  fileProvider,
  listProvider,
  repoProvider,
  tagProvider,
  worktreeProvider,
  type CommandProviderOptions,
  type FileProviderOptions,
  type ListProviderOptions,
  type RegistryView,
} from './providers.js';
export {
  SearchIndex,
  searchLimit,
  type ProviderFailure,
  type RebuildReport,
  type SearchIndexOptions,
} from './search-index.js';
export * as searchSpec from './spec.js';
export {
  searchKinds,
  type SearchEntry,
  type SearchHit,
  type SearchKind,
  type SearchProvider,
  type SearchQueryOptions,
  type SearchSession,
  type Spec as SearchSpec,
} from './types.js';
