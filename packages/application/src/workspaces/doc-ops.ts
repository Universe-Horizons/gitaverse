/**
 * Pure operations on the workspaces document. Every function returns a new document (the input
 * is never modified) and keeps the document invariants of `workspacesDocumentSchema`: unique ids,
 * no unknown repository references, no repository listed twice in a workspace.
 */
import { baseName, pathKeyOf } from './internal/paths.js';
import {
  uniqueId,
  type RepoRecord,
  type Workspace,
  type WorkspaceKind,
  type WorkspaceRecord,
  type WorkspaceRepo,
  type WorkspacesDocument,
} from './model.js';

/** A repository a synced workspace should contain. */
export interface SyncEntry {
  readonly path: string;
  /** Display name proposed by the source (a `.code-workspace` folder name). */
  readonly alias?: string;
}

/** What a reconcile changed. */
export interface ReconcileOutcome {
  readonly doc: WorkspacesDocument;
  readonly workspaceId: string;
  readonly created: boolean;
  /** Repositories newly listed / no longer listed in the workspace. */
  readonly added: readonly string[];
  readonly removed: readonly string[];
}

const nameKey = (name: string): string => name.normalize('NFC').toLowerCase();

/** Case-insensitive, normalised name comparison key. */
export { nameKey };

/** The record for `path` (compared by path key), if any. */
export function repoByPath(doc: WorkspacesDocument, path: string): RepoRecord | undefined {
  const key = pathKeyOf(path);
  return doc.repos.find((r) => pathKeyOf(r.path) === key);
}

/** A workspace name that is unique (case-insensitively): `name`, `name (2)`, ... */
export function uniqueName(doc: WorkspacesDocument, name: string, ignoreId?: string): string {
  const taken = new Set(
    doc.workspaces.filter((w) => w.id !== ignoreId).map((w) => nameKey(w.name)),
  );
  if (!taken.has(nameKey(name))) return name;
  for (let i = 2; ; i++) {
    const candidate = `${name} (${String(i)})`;
    if (!taken.has(nameKey(candidate))) return candidate;
  }
}

/** Drops repository records that no workspace lists and that are not favourites. */
export function collectGarbage(doc: WorkspacesDocument): WorkspacesDocument {
  const used = new Set(doc.workspaces.flatMap((w) => w.repoIds));
  const repos = doc.repos.filter((r) => used.has(r.id) || r.favourite);
  return repos.length === doc.repos.length ? doc : { ...doc, repos };
}

/** Appends a new empty workspace. */
export function addWorkspace(
  doc: WorkspacesDocument,
  spec: {
    readonly name: string;
    readonly kind: WorkspaceKind;
    readonly source?: string;
    readonly color?: string;
  },
  now: number,
): { readonly doc: WorkspacesDocument; readonly record: WorkspaceRecord } {
  const taken = new Set(doc.workspaces.map((w) => w.id));
  const record: WorkspaceRecord = {
    id: uniqueId(spec.name, 'workspace', taken),
    name: spec.name,
    kind: spec.kind,
    ...(spec.source === undefined ? {} : { source: spec.source }),
    ...(spec.color === undefined ? {} : { color: spec.color }),
    hidden: false,
    favourite: false,
    order: doc.workspaces.reduce((m, w) => Math.max(m, w.order + 1), 0),
    repoIds: [],
    excluded: [],
    createdAt: now,
  };
  return { doc: { ...doc, workspaces: [...doc.workspaces, record] }, record };
}

/** Adds a repository record for `path` (an existing one is returned unchanged). */
export function ensureRepo(
  doc: WorkspacesDocument,
  path: string,
  now: number,
  alias?: string,
): { readonly doc: WorkspacesDocument; readonly record: RepoRecord; readonly created: boolean } {
  const existing = repoByPath(doc, path);
  if (existing !== undefined) return { doc, record: existing, created: false };
  const taken = new Set(doc.repos.map((r) => r.id));
  const record: RepoRecord = {
    id: uniqueId(baseName(path), 'repo', taken),
    path,
    ...(alias === undefined ? {} : { alias }),
    favourite: false,
    addedAt: now,
  };
  return { doc: { ...doc, repos: [...doc.repos, record] }, record, created: true };
}

/**
 * Makes the synced workspace (`kind`, `source`) list exactly `entries` (minus its excluded
 * paths), creating it when it does not exist. Existing repository records (and so favourites,
 * aliases and ids) are kept; records no longer used by any workspace are collected. With
 * `partial` (the entries come from a truncated scan) current members missing from `entries` stay.
 */
export function reconcileSynced(
  doc: WorkspacesDocument,
  spec: {
    readonly kind: Exclude<WorkspaceKind, 'manual'>;
    readonly source: string;
    readonly name: string;
  },
  entries: readonly SyncEntry[],
  now: number,
  /** `entries` is incomplete (a truncated scan): current members are kept, none removed. */
  partial = false,
): ReconcileOutcome {
  const sourceKey = pathKeyOf(spec.source);
  let working = doc;
  let created = false;
  let ws = working.workspaces.find(
    (w) => w.kind === spec.kind && w.source !== undefined && pathKeyOf(w.source) === sourceKey,
  );
  if (ws === undefined) {
    const added = addWorkspace(
      working,
      { name: uniqueName(working, spec.name), kind: spec.kind, source: spec.source },
      now,
    );
    working = added.doc;
    ws = added.record;
    created = true;
  }
  const excluded = new Set(ws.excluded.map(pathKeyOf));
  // Indexed once: a scan can return thousands of entries against thousands of records.
  const byKey = new Map(working.repos.map((r) => [pathKeyOf(r.path), r]));
  const takenIds = new Set(working.repos.map((r) => r.id));
  const newRecords: RepoRecord[] = [];
  const ids: string[] = [];
  const seen = new Set<string>();
  for (const entry of entries) {
    const key = pathKeyOf(entry.path);
    if (excluded.has(key) || seen.has(key)) continue;
    seen.add(key);
    let record = byKey.get(key);
    if (record === undefined) {
      record = {
        id: uniqueId(baseName(entry.path), 'repo', takenIds),
        path: entry.path,
        ...(entry.alias === undefined ? {} : { alias: entry.alias }),
        favourite: false,
        addedAt: now,
      };
      takenIds.add(record.id);
      byKey.set(key, record);
      newRecords.push(record);
    }
    ids.push(record.id);
  }
  if (newRecords.length > 0) working = { ...working, repos: [...working.repos, ...newRecords] };
  if (partial) {
    const listed = new Set(ids);
    for (const id of ws.repoIds) if (!listed.has(id)) ids.push(id);
  }
  const previous = new Set(ws.repoIds);
  const next = new Set(ids);
  const added = ids.filter((id) => !previous.has(id));
  const removed = ws.repoIds.filter((id) => !next.has(id));
  const updated: WorkspaceRecord = { ...ws, repoIds: ids, syncedAt: now };
  working = {
    ...working,
    workspaces: working.workspaces.map((w) => (w.id === ws.id ? updated : w)),
  };
  return {
    doc: collectGarbage(working),
    workspaceId: ws.id,
    created,
    added,
    removed,
  };
}

const repoIndexes = new WeakMap<WorkspacesDocument, ReadonlyMap<string, RepoRecord>>();

/** Repository records by id; documents are immutable, so the index is cached per document. */
export function repoIndex(doc: WorkspacesDocument): ReadonlyMap<string, RepoRecord> {
  let m = repoIndexes.get(doc);
  if (m === undefined) {
    m = new Map(doc.repos.map((r) => [r.id, r]));
    repoIndexes.set(doc, m);
  }
  return m;
}

/** The public view of a workspace. `missing` maps repo ids to the file-system check, if made. */
export function viewOf(
  doc: WorkspacesDocument,
  ws: WorkspaceRecord,
  missing?: ReadonlyMap<string, boolean>,
): Workspace {
  const byId = repoIndex(doc);
  const repos: WorkspaceRepo[] = [];
  for (const id of ws.repoIds) {
    const r = byId.get(id);
    if (r === undefined) continue;
    const m = missing?.get(id);
    repos.push({
      id: r.id,
      path: r.path,
      ...(r.alias === undefined ? {} : { alias: r.alias }),
      name: r.alias ?? (baseName(r.path) || r.path),
      favourite: r.favourite,
      ...(m === undefined ? {} : { missing: m }),
    });
  }
  return {
    id: ws.id,
    name: ws.name,
    kind: ws.kind,
    ...(ws.source === undefined ? {} : { source: ws.source }),
    ...(ws.color === undefined ? {} : { color: ws.color }),
    hidden: ws.hidden,
    favourite: ws.favourite,
    order: ws.order,
    repos,
    excluded: ws.excluded,
    createdAt: ws.createdAt,
    ...(ws.syncedAt === undefined ? {} : { syncedAt: ws.syncedAt }),
  };
}
