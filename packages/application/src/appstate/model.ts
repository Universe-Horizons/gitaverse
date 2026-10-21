/**
 * Persisted application-state model: the zod schemas are the source of truth, the public types
 * are inferred from them (so a type test can pin `z.infer` to the exported names).
 */
import { z } from 'zod';

import { parseRefName, type GraphFilters, type RefName } from '@git-averse/domain';

/** The persisted keys; each one is its own document in the `DocumentStorePort`. */
export const appStateKeys = ['recents', 'favourites', 'tabs', 'repoUi'] as const;

/** One of {@link appStateKeys}. */
export type AppStateKey = (typeof appStateKeys)[number];

/** Schema version written by this build for every document. */
export const CURRENT_SCHEMA_VERSION = 1;

/** Maximum number of recent repositories kept (oldest dropped). */
export const RECENTS_CAP = 50;
/** Maximum number of favourite repositories. */
export const FAVOURITES_CAP = 1000;
/** Maximum number of open tabs. */
export const TABS_CAP = 100;
/** Maximum number of repositories with remembered UI state (oldest-inserted dropped). */
export const REPO_UI_CAP = 1000;
/** Default and minimum "Initial commits in graph" (GitKraken default 2000, minimum 500). */
export const DEFAULT_INITIAL_COMMIT_LIMIT = 2000;
export const MIN_INITIAL_COMMIT_LIMIT = 500;
export const MAX_INITIAL_COMMIT_LIMIT = 1_000_000;

/** Document names in the store, one per key. */
export const documentNames: Readonly<Record<AppStateKey, string>> = Object.freeze({
  recents: 'appstate/recents',
  favourites: 'appstate/favourites',
  tabs: 'appstate/tabs',
  repoUi: 'appstate/repo-ui',
});

const pathSchema = z.string().min(1).max(4096);
const aliasSchema = z.string().min(1).max(256);
const timestampSchema = z.number().int().nonnegative();

/** A recently opened repository. */
export const recentRepoSchema = z
  .object({
    path: pathSchema,
    alias: aliasSchema.optional(),
    lastOpenedAt: timestampSchema,
    /** The folder was not found when last opened (shown greyed out on the start screen). */
    missing: z.boolean(),
  })
  .readonly();
export type RecentRepo = z.infer<typeof recentRepoSchema>;

/** A favourite repository. */
export const favouriteRepoSchema = z
  .object({ path: pathSchema, addedAt: timestampSchema })
  .readonly();
export type FavouriteRepo = z.infer<typeof favouriteRepoSchema>;

/** An open repository tab (F-020). Worktrees of one repository share a `worktreeGroup`. */
export const openTabSchema = z
  .object({
    repoPath: pathSchema,
    alias: aliasSchema.optional(),
    worktreeGroup: z.string().min(1).max(4096).optional(),
    order: z.number().int().nonnegative(),
  })
  .readonly();
export type OpenTab = z.infer<typeof openTabSchema>;

/** Configurable graph columns (F-003). */
export const graphColumnIds = ['refs', 'graph', 'message', 'author', 'date', 'sha'] as const;
export const graphColumnSchema = z
  .object({
    id: z.enum(graphColumnIds),
    visible: z.boolean(),
    width: z.number().int().min(16).max(4000).optional(),
  })
  .readonly();
export type GraphColumn = z.infer<typeof graphColumnSchema>;

/** The default column layout: Branch/Tag, Graph and Message on; Author, Date and SHA off. */
export const defaultGraphColumns: readonly GraphColumn[] = Object.freeze([
  { id: 'refs', visible: true },
  { id: 'graph', visible: true },
  { id: 'message', visible: true },
  { id: 'author', visible: false },
  { id: 'date', visible: false },
  { id: 'sha', visible: false },
]);

const refNameSchema = z.string().transform((s, ctx): RefName => {
  const r = parseRefName(s);
  if (r.ok) return r.value;
  ctx.addIssue({ code: z.ZodIssueCode.custom, message: 'invalid ref name' });
  return z.NEVER;
});

/** Domain `GraphFilters` as stored; absent optional flags stay absent. */
export const graphFiltersSchema = z
  .object({
    hidden: z.array(refNameSchema).max(10_000),
    soloed: z.array(refNameSchema).max(10_000),
    hideRemotes: z.boolean().optional(),
    hideTags: z.boolean().optional(),
    hideStashes: z.boolean().optional(),
    smart: z.boolean().optional(),
    authors: z.array(z.string().max(512)).max(1000).optional(),
    firstParent: z.boolean().optional(),
  })
  .transform((f): GraphFilters => {
    const out: {
      -readonly [K in keyof GraphFilters]: GraphFilters[K];
    } = { hidden: f.hidden, soloed: f.soloed };
    if (f.hideRemotes !== undefined) out.hideRemotes = f.hideRemotes;
    if (f.hideTags !== undefined) out.hideTags = f.hideTags;
    if (f.hideStashes !== undefined) out.hideStashes = f.hideStashes;
    if (f.smart !== undefined) out.smart = f.smart;
    if (f.authors !== undefined) out.authors = f.authors;
    if (f.firstParent !== undefined) out.firstParent = f.firstParent;
    return out;
  });

const refStringSchema = z.string().min(1).max(1024);

/** Per-repository UI state (F-003, F-005, F-006, F-007). */
export const perRepoUiStateSchema = z
  .object({
    graphColumns: z.array(graphColumnSchema).max(32).readonly().default(defaultGraphColumns),
    hiddenRefs: z.array(refStringSchema).max(10_000).readonly().default([]),
    soloedRefs: z.array(refStringSchema).max(10_000).readonly().default([]),
    filters: graphFiltersSchema.default({ hidden: [], soloed: [] }),
    initialCommitLimit: z
      .number()
      .int()
      .min(MIN_INITIAL_COMMIT_LIMIT)
      .max(MAX_INITIAL_COMMIT_LIMIT)
      .default(DEFAULT_INITIAL_COMMIT_LIMIT),
  })
  .readonly();
export type PerRepoUiState = z.infer<typeof perRepoUiStateSchema>;

/** A fresh default {@link PerRepoUiState}. */
export function defaultPerRepoUiState(): PerRepoUiState {
  return {
    graphColumns: defaultGraphColumns,
    hiddenRefs: [],
    soloedRefs: [],
    filters: { hidden: [], soloed: [] },
    initialCommitLimit: DEFAULT_INITIAL_COMMIT_LIMIT,
  };
}

const version = z.literal(CURRENT_SCHEMA_VERSION);

/** The current-version document schema of each key. */
export const appStateSchemas = {
  recents: z.object({
    schemaVersion: version,
    items: z.array(recentRepoSchema).max(RECENTS_CAP).readonly(),
  }),
  favourites: z.object({
    schemaVersion: version,
    items: z.array(favouriteRepoSchema).max(FAVOURITES_CAP).readonly(),
  }),
  tabs: z.object({
    schemaVersion: version,
    items: z.array(openTabSchema).max(TABS_CAP).readonly(),
  }),
  /** Entries are an array (not a record) so a repository key such as `__proto__` is harmless. */
  repoUi: z.object({
    schemaVersion: version,
    repos: z
      .array(z.object({ key: z.string().min(1).max(4096), state: perRepoUiStateSchema }).readonly())
      .max(REPO_UI_CAP)
      .readonly(),
  }),
} as const;

export type RecentsDoc = z.infer<typeof appStateSchemas.recents>;
export type FavouritesDoc = z.infer<typeof appStateSchemas.favourites>;
export type TabsDoc = z.infer<typeof appStateSchemas.tabs>;
export type RepoUiDoc = z.infer<typeof appStateSchemas.repoUi>;

/** The document type of each key. */
export interface AppStateDocs {
  readonly recents: RecentsDoc;
  readonly favourites: FavouritesDoc;
  readonly tabs: TabsDoc;
  readonly repoUi: RepoUiDoc;
}

/** Empty documents (what a missing document reads as). */
export function emptyDocs(): { -readonly [K in AppStateKey]: AppStateDocs[K] } {
  const v = CURRENT_SCHEMA_VERSION;
  return {
    recents: { schemaVersion: v, items: [] },
    favourites: { schemaVersion: v, items: [] },
    tabs: { schemaVersion: v, items: [] },
    repoUi: { schemaVersion: v, repos: [] },
  };
}

/**
 * Comparison key of a repository path: trailing separators trimmed; Windows-style paths
 * (drive letter or UNC) compare case-insensitively and with `/` for `\`.
 */
export function pathKey(path: string): string {
  const trimmed = trimTrailingSeparators(path);
  if (/^[A-Za-z]:[\\/]/.test(trimmed) || trimmed.startsWith('\\\\')) {
    return trimmed.replace(/\\/g, '/').toLowerCase();
  }
  return trimmed;
}

/** Trims trailing `/` and `\` but never reduces a path to nothing (`/`, `C:\` stay). */
export function trimTrailingSeparators(path: string): string {
  let end = path.length;
  while (end > 1 && (path[end - 1] === '/' || path[end - 1] === '\\')) end--;
  const trimmed = path.slice(0, end);
  // `C:` would lose its root separator.
  return /^[A-Za-z]:$/.test(trimmed) && end < path.length ? path.slice(0, end + 1) : trimmed;
}
