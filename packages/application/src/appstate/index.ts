/**
 * App state (module M-15): persisted recents, favourites, open tabs and per-repository UI state
 * over `DocumentStorePort`, with zod schemas, numbered migrations, change events and
 * external-change reload.
 *
 * Notes and deviations from the plan's interface sketch (implementation-plan.md, M-15), minimal:
 *
 * 1. Mutating methods take an optional trailing `CallOptions` (coding-standards §6); `load(o?)`
 *    as specified. `AppStateService` also has `dispose()` (stops the store watchers).
 * 2. Public types are inferred from the zod schemas (`z.infer`), so `RecentRepo`, `FavouriteRepo`,
 *    `OpenTab`, `GraphColumn` and `PerRepoUiState` have `?: T | undefined` optionals instead of
 *    the sketch's `?: T`. `favourites.list()` returns `FavouriteRepo` (`{ path, addedAt }`).
 * 3. `appStateSchemas` holds the current-version *document* schemas
 *    (`{ schemaVersion, items | repos }`); the entity schemas are exported beside them.
 *    Per-repository UI state is stored as a `{ key, state }[]` list, not a record.
 * 4. `Migration` is `{ key, from, to, migrate(doc): Result<unknown> }`; `migrateDocument`
 *    applies a chain. Unversioned (version 0) prototype documents are upgraded to version 1.
 * 5. `GraphColumn` and the default column layout are defined here: `@git-averse/domain` has no
 *    such type.
 */
export { AppStateService, type AppStateEvents } from './service.js';
export {
  CURRENT_SCHEMA_VERSION,
  DEFAULT_INITIAL_COMMIT_LIMIT,
  FAVOURITES_CAP,
  MAX_INITIAL_COMMIT_LIMIT,
  MIN_INITIAL_COMMIT_LIMIT,
  RECENTS_CAP,
  REPO_UI_CAP,
  TABS_CAP,
  appStateKeys,
  appStateSchemas,
  defaultGraphColumns,
  defaultPerRepoUiState,
  documentNames,
  favouriteRepoSchema,
  graphColumnIds,
  graphColumnSchema,
  graphFiltersSchema,
  openTabSchema,
  pathKey,
  perRepoUiStateSchema,
  recentRepoSchema,
  type AppStateDocs,
  type AppStateKey,
  type FavouriteRepo,
  type GraphColumn,
  type OpenTab,
  type PerRepoUiState,
  type RecentRepo,
} from './model.js';
export {
  documentVersion,
  migrateDocument,
  migrations,
  type Migrated,
  type Migration,
} from './migrations.js';
