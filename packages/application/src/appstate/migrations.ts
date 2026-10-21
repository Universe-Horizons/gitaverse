/**
 * Numbered document migrations (Migration chain): each step upgrades one key's document by one
 * schema version. Documents without a `schemaVersion` are version 0 (the pre-release prototype
 * formats, which stored bare arrays / records).
 */
import { AppError, err, ok, type Result } from '@git-averse/kernel';

import {
  CURRENT_SCHEMA_VERSION,
  DEFAULT_INITIAL_COMMIT_LIMIT,
  MAX_INITIAL_COMMIT_LIMIT,
  MIN_INITIAL_COMMIT_LIMIT,
  defaultGraphColumns,
  graphColumnIds,
  type AppStateKey,
} from './model.js';

/** One upgrade step of one key's document from version `from` to `from + 1`. */
export interface Migration {
  readonly key: AppStateKey;
  readonly from: number;
  readonly to: number;
  /** Pure; `Err(ParseError)` when the document cannot be salvaged. */
  readonly migrate: (doc: unknown) => Result<unknown>;
}

function parseError(key: AppStateKey, reason: string): AppError {
  return AppError.create({
    code: 'ParseError',
    message: {
      key: 'error.appstate.migration',
      fallback: 'The saved {key} cannot be upgraded: {reason}',
      params: { key, reason },
    },
    details: { key },
  });
}

function isRecord(x: unknown): x is Record<string, unknown> {
  return typeof x === 'object' && x !== null && !Array.isArray(x);
}

function str(x: unknown): string | undefined {
  return typeof x === 'string' && x.length > 0 ? x : undefined;
}

function count(x: unknown, fallback: number): number {
  return typeof x === 'number' && Number.isInteger(x) && x >= 0 ? x : fallback;
}

/** A legacy commit limit, or the default when it is not an integer in the supported range. */
function commitLimit(x: unknown): number {
  const n = count(x, DEFAULT_INITIAL_COMMIT_LIMIT);
  return n >= MIN_INITIAL_COMMIT_LIMIT && n <= MAX_INITIAL_COMMIT_LIMIT
    ? n
    : DEFAULT_INITIAL_COMMIT_LIMIT;
}

/** Path of a legacy entry: a bare string or an object with `path` / `repoPath`. */
function legacyPath(entry: unknown): string | undefined {
  if (typeof entry === 'string') return str(entry);
  return isRecord(entry) ? (str(entry['path']) ?? str(entry['repoPath'])) : undefined;
}

function v0List(
  key: AppStateKey,
  doc: unknown,
  item: (entry: unknown, index: number) => Record<string, unknown> | undefined,
): Result<unknown> {
  if (!Array.isArray(doc)) return err(parseError(key, 'expected a list'));
  const items: Record<string, unknown>[] = [];
  doc.forEach((entry: unknown, index) => {
    const mapped = item(entry, index);
    if (mapped !== undefined) items.push(mapped);
  });
  return ok({ schemaVersion: 1, items });
}

function withAlias(entry: unknown, base: Record<string, unknown>): Record<string, unknown> {
  const alias = isRecord(entry) ? (str(entry['alias']) ?? str(entry['name'])) : undefined;
  return alias === undefined ? base : { ...base, alias };
}

function v0ToV1RepoUi(doc: unknown): Result<unknown> {
  if (!isRecord(doc)) return err(parseError('repoUi', 'expected a record'));
  const repos: unknown[] = [];
  for (const [key, value] of Object.entries(doc)) {
    if (key === '' || !isRecord(value)) continue;
    const columns = value['columns'];
    const graphColumns = Array.isArray(columns)
      ? graphColumnIds.map((id) => ({ id, visible: columns.includes(id) }))
      : defaultGraphColumns;
    const strings = (x: unknown): string[] =>
      Array.isArray(x) ? x.filter((s): s is string => typeof s === 'string' && s !== '') : [];
    repos.push({
      key,
      state: {
        graphColumns,
        hiddenRefs: strings(value['hidden']),
        soloedRefs: strings(value['solo']),
        filters: { hidden: [], soloed: [] },
        initialCommitLimit: commitLimit(value['commitLimit']),
      },
    });
  }
  return ok({ schemaVersion: 1, repos });
}

/** Every migration, ordered by key then version. */
export const migrations: readonly Migration[] = Object.freeze([
  {
    key: 'recents',
    from: 0,
    to: 1,
    migrate: (doc) =>
      v0List('recents', doc, (entry) => {
        const path = legacyPath(entry);
        if (path === undefined) return undefined;
        const when = isRecord(entry) ? (entry['lastOpened'] ?? entry['lastOpenedAt']) : undefined;
        return withAlias(entry, { path, lastOpenedAt: count(when, 0), missing: false });
      }),
  },
  {
    key: 'favourites',
    from: 0,
    to: 1,
    migrate: (doc) =>
      v0List('favourites', doc, (entry) => {
        const path = legacyPath(entry);
        return path === undefined ? undefined : { path, addedAt: 0 };
      }),
  },
  {
    key: 'tabs',
    from: 0,
    to: 1,
    migrate: (doc) =>
      v0List('tabs', doc, (entry, index) => {
        const repoPath = legacyPath(entry);
        if (repoPath === undefined) return undefined;
        const group = isRecord(entry) ? str(entry['group']) : undefined;
        const base = withAlias(entry, { repoPath, order: index });
        return group === undefined ? base : { ...base, worktreeGroup: group };
      }),
  },
  { key: 'repoUi', from: 0, to: 1, migrate: v0ToV1RepoUi },
]);

/** Result of {@link migrateDocument}. */
export interface Migrated {
  readonly doc: unknown;
  /** The version the document had before migrating. */
  readonly fromVersion: number;
  readonly migrated: boolean;
}

/** The `schemaVersion` of a stored document, or 0 when it has none. */
export function documentVersion(doc: unknown): number | undefined {
  if (!isRecord(doc) || !('schemaVersion' in doc)) return 0;
  const v = doc['schemaVersion'];
  return typeof v === 'number' && Number.isInteger(v) && v >= 0 ? v : undefined;
}

/**
 * Upgrades `doc` of `key` to `target` through the chain.
 *
 * @returns Err `ParseError` when the version is malformed or a step is missing or fails; Err
 * `Unsupported` when the document is newer than `target` (written by a newer build).
 */
export function migrateDocument(
  key: AppStateKey,
  doc: unknown,
  chain: readonly Migration[] = migrations,
  target: number = CURRENT_SCHEMA_VERSION,
): Result<Migrated> {
  const fromVersion = documentVersion(doc);
  if (fromVersion === undefined) return err(parseError(key, 'invalid schemaVersion'));
  if (fromVersion > target) {
    return err(
      AppError.create({
        code: 'Unsupported',
        message: {
          key: 'error.appstate.newer',
          fallback: 'The saved {key} was written by a newer version of the app.',
          params: { key },
        },
        details: { key, schemaVersion: fromVersion },
      }),
    );
  }
  let current = doc;
  for (let v = fromVersion; v < target; v++) {
    const step = chain.find((m) => m.key === key && m.from === v);
    if (step === undefined) return err(parseError(key, `no migration from version ${String(v)}`));
    const r = step.migrate(current);
    if (!r.ok) return r;
    current = r.value;
  }
  return ok({ doc: current, fromVersion, migrated: fromVersion < target });
}
