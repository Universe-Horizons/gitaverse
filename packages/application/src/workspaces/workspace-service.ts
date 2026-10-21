/**
 * `WorkspaceService`: named groups of repositories (F-029, F-030). A workspace is `manual`
 * (repositories added one by one), a synced `folder` (every repository found below a directory) or
 * a `codeWorkspace` (the folders of a VS Code `.code-workspace` file). Repositories are shared
 * records, so relocating one that moved fixes every workspace that lists it.
 *
 * Composite: a workspace is a group of repositories and bulk actions treat it as one unit.
 * Observer: `events` reports every change, local or made by another process.
 */
import {
  AppError,
  EventBus,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Result,
} from '@git-averse/kernel';
import type { ClockPort, DocumentStorePort, FileSystemPort } from '@git-averse/ports';

import {
  runBulk,
  type BulkAction,
  type BulkDeps,
  type BulkOptions,
  type BulkProgress,
  type BulkResult,
} from './bulk.js';
import {
  codeWorkspaceName,
  MAX_CODE_WORKSPACE_LENGTH,
  parseCodeWorkspace,
  type SkippedFolder,
} from './code-workspace.js';
import {
  addWorkspace,
  collectGarbage,
  ensureRepo,
  nameKey,
  reconcileSynced,
  repoByPath,
  viewOf,
  type SyncEntry,
} from './doc-ops.js';
import { callOf } from './internal/call.js';
import { DocumentSlot } from './internal/doc-slot.js';
import { abortedError, fail, hasControlChars, invalid } from './internal/errors.js';
import { baseName, normalizeAbsolute, pathKeyOf } from './internal/paths.js';
import { clampConcurrency, mapPool } from './internal/pool.js';
import {
  MAX_NAME_LENGTH,
  MAX_WORKSPACES,
  WORKSPACES_SCHEMA_VERSION,
  colorSchema,
  emptyDocument,
  workspacesDocumentName,
  workspacesDocumentSchema,
  type RepoRecord,
  type Workspace,
  type WorkspaceRecord,
  type WorkspaceRepo,
  type WorkspacesDocument,
} from './model.js';
import {
  detectRepository,
  findRepositoryRoot,
  scanForRepositories,
  type ScanOptions,
} from './repo-scan.js';

/** Why the workspaces changed. */
export type WorkspaceChangeReason =
  'created' | 'updated' | 'removed' | 'reordered' | 'repos' | 'relocated' | 'synced' | 'reloaded';

/** Events of {@link WorkspaceService}. */
export interface WorkspaceEvents {
  'workspaces.changed': {
    readonly reason: WorkspaceChangeReason;
    readonly workspaceId?: string;
    readonly repoId?: string;
  };
  /** Progress of a bulk run. */
  'workspaces.bulk': BulkProgress;
}

/** Dependencies of {@link WorkspaceService}. Bulk actions need `sessions` and the service they use. */
export interface WorkspaceServiceDeps {
  readonly store: DocumentStorePort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  readonly fs: FileSystemPort;
  readonly sessions?: BulkDeps['sessions'];
  readonly fetch?: BulkDeps['fetch'];
  readonly pull?: BulkDeps['pull'];
  /** Default bulk concurrency (3). */
  readonly concurrency?: number;
}

/** Options of {@link WorkspaceService.list}. */
export interface ListOptions extends CallOptions {
  /** Check which repositories still exist (sets `WorkspaceRepo.missing`). */
  readonly checkMissing?: boolean;
}

/** Input of {@link WorkspaceService.create}. */
export interface WorkspaceSpec {
  readonly name: string;
  /** `#rrggbb`. */
  readonly color?: string;
}

/** Input of {@link WorkspaceService.update}; `color: null` removes the colour. */
export interface WorkspacePatch {
  readonly name?: string;
  readonly color?: string | null;
  readonly hidden?: boolean;
  readonly favourite?: boolean;
}

/** An entry a synced workspace could not take. */
export interface SyncSkipped {
  readonly path: string;
  readonly reason:
    SkippedFolder['reason'] | 'missing' | 'notARepository' | 'unreadable' | 'excluded';
}

/** What a sync or import did. */
export interface SyncResult {
  readonly workspace: Workspace;
  /** The workspace did not exist before. */
  readonly created: boolean;
  readonly added: number;
  readonly removed: number;
  readonly skipped: readonly SyncSkipped[];
  /** The folder scan stopped at a limit; existing members were then kept, none removed. */
  readonly truncated: boolean;
}

/** A repository whose folder no longer exists. */
export interface MissingRepo {
  readonly repo: WorkspaceRepo;
  /** Names of the workspaces that list it. */
  readonly workspaces: readonly string[];
}

type Mutable<T> = { -readonly [K in keyof T]: T[K] };

const checkConcurrency = 8;

function notFound(what: 'workspace' | 'repo', id: string): AppError {
  return fail(
    'NotFound',
    `${what}.notFound`,
    `There is no ${what} {id}.`,
    { id },
    { reason: `${what}NotFound` },
  );
}

function validName(name: string): Result<string> {
  const n = name.trim();
  if (n === '' || n.length > MAX_NAME_LENGTH || hasControlChars(n)) {
    return err(
      invalid(
        'name.invalid',
        'A workspace name must have 1 to {max} characters and no control characters.',
        {
          max: MAX_NAME_LENGTH,
        },
      ),
    );
  }
  return ok(n);
}

function absolute(path: string): Result<string> {
  const n = path.includes('\0') ? undefined : normalizeAbsolute(path.trim());
  if (n === undefined) {
    return err(invalid('path.notAbsolute', 'The path {path} is not an absolute path.', { path }));
  }
  return ok(n);
}

/**
 * Workspaces over a `DocumentStorePort` (one versioned document; optimistic concurrency, corrupt
 * documents are quarantined, changes by other processes are picked up).
 */
export class WorkspaceService {
  /** `workspaces.changed` after every change; `workspaces.bulk` during bulk runs. */
  readonly events = new EventBus<WorkspaceEvents>();

  readonly #deps: WorkspaceServiceDeps;
  readonly #slot: DocumentSlot<WorkspacesDocument>;
  #loaded = false;

  constructor(deps: WorkspaceServiceDeps) {
    this.#deps = deps;
    this.#slot = new DocumentSlot<WorkspacesDocument>({
      store: deps.store,
      clock: deps.clock,
      logger: deps.logger,
      name: workspacesDocumentName,
      label: 'workspaces',
      schema: workspacesDocumentSchema,
      empty: emptyDocument,
      currentVersion: WORKSPACES_SCHEMA_VERSION,
    });
  }

  /**
   * Reads the stored workspaces and starts watching the store. Call once before use.
   *
   * @returns Err `Io`; `ParseError` / `Unsupported` when the stored document was unusable (the
   *   service then works on an empty one and refuses to overwrite a newer document).
   */
  async load(o?: CallOptions): AsyncResult<void> {
    const r = await this.#slot.load(o);
    this.#slot.watch((changed) => {
      if (changed) this.events.emit('workspaces.changed', { reason: 'reloaded' });
    });
    this.#loaded = true;
    if (!r.ok) return r;
    if (r.value) this.events.emit('workspaces.changed', { reason: 'reloaded' });
    return ok(undefined);
  }

  /** Stops watching the store. */
  dispose(): void {
    this.#slot.dispose();
  }

  /** The workspaces ordered by `order`, then name. */
  async list(o: ListOptions = {}): AsyncResult<readonly Workspace[]> {
    const doc = this.#slot.value;
    const sorted = [...doc.workspaces].sort(
      (a, b) => a.order - b.order || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0),
    );
    let missing: Map<string, boolean> | undefined;
    if (o.checkMissing === true) {
      const m = await this.#checkMissing(doc, o);
      if (!m.ok) return m;
      missing = m.value;
    }
    return ok(sorted.map((w) => viewOf(doc, w, missing)));
  }

  /** One workspace. Err `NotFound`. */
  async get(id: string, o?: ListOptions): AsyncResult<Workspace> {
    const doc = this.#slot.value;
    const ws = doc.workspaces.find((w) => w.id === id);
    if (ws === undefined) return err(notFound('workspace', id));
    let missing: Map<string, boolean> | undefined;
    if (o?.checkMissing === true) {
      const m = await this.#checkMissing({ ...doc, workspaces: [ws] }, o);
      if (!m.ok) return m;
      missing = m.value;
    }
    return ok(viewOf(doc, ws, missing));
  }

  /** Repositories whose folder is gone, with the workspaces that list them (F-029 relocate). */
  async missingRepos(o?: CallOptions): AsyncResult<readonly MissingRepo[]> {
    const doc = this.#slot.value;
    const m = await this.#checkMissing(doc, o);
    if (!m.ok) return m;
    const listedBy = new Map<string, string[]>();
    for (const w of doc.workspaces) {
      for (const id of w.repoIds) {
        if (m.value.get(id) !== true) continue;
        const names = listedBy.get(id);
        if (names === undefined) listedBy.set(id, [w.name]);
        else names.push(w.name);
      }
    }
    const out: MissingRepo[] = [];
    for (const r of doc.repos) {
      const names = listedBy.get(r.id);
      if (names === undefined) continue;
      out.push({
        repo: {
          id: r.id,
          path: r.path,
          ...(r.alias === undefined ? {} : { alias: r.alias }),
          name: r.alias ?? (baseName(r.path) || r.path),
          favourite: r.favourite,
          missing: true,
        },
        workspaces: names,
      });
    }
    return ok(out);
  }

  /**
   * Creates an empty manual workspace.
   *
   * @returns Err `InvalidArgument` (bad name or colour), `PreconditionFailed` (`alreadyExists`:
   *   the name is taken, compared case-insensitively; `limit`: too many workspaces).
   */
  async create(spec: WorkspaceSpec, o?: CallOptions): AsyncResult<Workspace> {
    const name = validName(spec.name);
    if (!name.ok) return name;
    if (spec.color !== undefined && !colorSchema.safeParse(spec.color).success) {
      return err(invalid('color.invalid', 'A colour must look like #rrggbb.'));
    }
    let id = '';
    const r = await this.#change(
      'created',
      (doc) => {
        if (doc.workspaces.some((w) => nameKey(w.name) === nameKey(name.value))) {
          return err(taken(name.value));
        }
        if (doc.workspaces.length >= MAX_WORKSPACES) return err(limit());
        const added = addWorkspace(
          doc,
          {
            name: name.value,
            kind: 'manual',
            ...(spec.color === undefined ? {} : { color: spec.color }),
          },
          this.#deps.clock.now(),
        );
        id = added.record.id;
        return ok(added.doc);
      },
      () => ({ workspaceId: id }),
      o,
    );
    if (!r.ok) return r;
    return this.get(id);
  }

  /** Renames, recolours, hides or favourites a workspace. Err `NotFound`, `InvalidArgument`, `PreconditionFailed`. */
  async update(id: string, patch: WorkspacePatch, o?: CallOptions): AsyncResult<Workspace> {
    let name: string | undefined;
    if (patch.name !== undefined) {
      const n = validName(patch.name);
      if (!n.ok) return n;
      name = n.value;
    }
    if (typeof patch.color === 'string' && !colorSchema.safeParse(patch.color).success) {
      return err(invalid('color.invalid', 'A colour must look like #rrggbb.'));
    }
    const r = await this.#change(
      'updated',
      (doc) => {
        const ws = doc.workspaces.find((w) => w.id === id);
        if (ws === undefined) return err(notFound('workspace', id));
        if (
          name !== undefined &&
          doc.workspaces.some((w) => w.id !== id && nameKey(w.name) === nameKey(name))
        ) {
          return err(taken(name));
        }
        const next: Mutable<WorkspaceRecord> = { ...ws };
        if (name !== undefined) next.name = name;
        if (patch.hidden !== undefined) next.hidden = patch.hidden;
        if (patch.favourite !== undefined) next.favourite = patch.favourite;
        if (patch.color === null) delete next.color;
        else if (patch.color !== undefined) next.color = patch.color;
        return ok({ ...doc, workspaces: doc.workspaces.map((w) => (w.id === id ? next : w)) });
      },
      () => ({ workspaceId: id }),
      o,
    );
    if (!r.ok) return r;
    return this.get(id);
  }

  /** Deletes a workspace (its repositories stay on disk; unused records are dropped). Err `NotFound`. */
  async remove(id: string, o?: CallOptions): AsyncResult<void> {
    const r = await this.#change(
      'removed',
      (doc) => {
        if (!doc.workspaces.some((w) => w.id === id)) return err(notFound('workspace', id));
        return ok(
          collectGarbage({ ...doc, workspaces: doc.workspaces.filter((w) => w.id !== id) }),
        );
      },
      () => ({ workspaceId: id }),
      o,
    );
    return r.ok ? ok(undefined) : r;
  }

  /** Sets the display order: `ids` must list every workspace exactly once. Err `InvalidArgument`. */
  async reorder(ids: readonly string[], o?: CallOptions): AsyncResult<void> {
    const r = await this.#change(
      'reordered',
      (doc) => {
        const known = new Set(doc.workspaces.map((w) => w.id));
        if (
          ids.length !== known.size ||
          new Set(ids).size !== ids.length ||
          !ids.every((i) => known.has(i))
        ) {
          return err(invalid('order.invalid', 'The order must list every workspace exactly once.'));
        }
        const order = new Map(ids.map((id, i) => [id, i]));
        return ok({
          ...doc,
          workspaces: doc.workspaces.map((w) => ({ ...w, order: order.get(w.id) ?? w.order })),
        });
      },
      () => ({}),
      o,
    );
    return r.ok ? ok(undefined) : r;
  }

  /**
   * Adds the repository at `path` to a manual workspace (idempotent).
   *
   * @returns Err `InvalidArgument` (relative path), `NotFound` (workspace, or the folder),
   *   `NotARepository`, `PreconditionFailed` (`syncedWorkspace`: its members come from the source;
   *   `limit`).
   */
  async addRepo(workspaceId: string, path: string, o?: CallOptions): AsyncResult<WorkspaceRepo> {
    const abs = absolute(path);
    if (!abs.ok) return abs;
    const pre = this.#manual(workspaceId);
    if (!pre.ok) return pre;
    const stat = await this.#deps.fs.stat(abs.value, o);
    if (!stat.ok) return stat;
    if (stat.value === null) {
      return err(
        fail('NotFound', 'path.missing', 'The folder {path} does not exist.', { path: abs.value }),
      );
    }
    const kind = await detectRepository(this.#deps.fs, abs.value, o);
    if (!kind.ok) return kind;
    if (kind.value === null) {
      return err(
        fail('NotARepository', 'path.notRepository', 'The folder {path} is not a repository.', {
          path: abs.value,
        }),
      );
    }
    let repoId = '';
    const r = await this.#change(
      'repos',
      (doc) => {
        const ws = doc.workspaces.find((w) => w.id === workspaceId);
        if (ws === undefined) return err(notFound('workspace', workspaceId));
        if (ws.kind !== 'manual') return err(synced(ws.id));
        const ensured = ensureRepo(doc, abs.value, this.#deps.clock.now());
        repoId = ensured.record.id;
        if (ws.repoIds.includes(repoId)) return ok(ensured.doc);
        return ok({
          ...ensured.doc,
          workspaces: ensured.doc.workspaces.map((w) =>
            w.id === workspaceId ? { ...w, repoIds: [...w.repoIds, repoId] } : w,
          ),
        });
      },
      () => ({ workspaceId, repoId }),
      o,
    );
    if (!r.ok) return r;
    return this.#repoView(repoId);
  }

  /**
   * Removes a repository from a workspace. In a synced workspace the path is remembered
   * (`excluded`) so the next sync does not bring it back. Err `NotFound`.
   */
  async removeRepo(workspaceId: string, repoId: string, o?: CallOptions): AsyncResult<void> {
    const r = await this.#change(
      'repos',
      (doc) => {
        const ws = doc.workspaces.find((w) => w.id === workspaceId);
        if (ws === undefined) return err(notFound('workspace', workspaceId));
        const rec = doc.repos.find((x) => x.id === repoId);
        if (rec === undefined || !ws.repoIds.includes(repoId)) return err(notFound('repo', repoId));
        const excluded =
          ws.kind === 'manual' || ws.excluded.some((p) => pathKeyOf(p) === pathKeyOf(rec.path))
            ? ws.excluded
            : [...ws.excluded, rec.path];
        return ok(
          collectGarbage({
            ...doc,
            workspaces: doc.workspaces.map((w) =>
              w.id === workspaceId
                ? { ...w, repoIds: w.repoIds.filter((i) => i !== repoId), excluded }
                : w,
            ),
          }),
        );
      },
      () => ({ workspaceId, repoId }),
      o,
    );
    return r.ok ? ok(undefined) : r;
  }

  /** Allows a path again in a synced workspace (undoes a `removeRepo`) and syncs it. */
  async include(workspaceId: string, path: string, o?: CallOptions): AsyncResult<SyncResult> {
    const abs = absolute(path);
    if (!abs.ok) return abs;
    const r = await this.#change(
      'updated',
      (doc) => {
        const ws = doc.workspaces.find((w) => w.id === workspaceId);
        if (ws === undefined) return err(notFound('workspace', workspaceId));
        const key = pathKeyOf(abs.value);
        return ok({
          ...doc,
          workspaces: doc.workspaces.map((w) =>
            w.id === workspaceId
              ? { ...w, excluded: w.excluded.filter((p) => pathKeyOf(p) !== key) }
              : w,
          ),
        });
      },
      () => ({ workspaceId }),
      o,
    );
    if (!r.ok) return r;
    return this.refresh(workspaceId, o);
  }

  /** Marks a repository as favourite (or not). Err `NotFound`. */
  async setFavourite(
    repoId: string,
    favourite: boolean,
    o?: CallOptions,
  ): AsyncResult<WorkspaceRepo> {
    let before: RepoRecord | undefined;
    const r = await this.#change(
      'updated',
      (doc) => {
        before = doc.repos.find((x) => x.id === repoId);
        if (before === undefined) return err(notFound('repo', repoId));
        const repos = doc.repos.map((x) => (x.id === repoId ? { ...x, favourite } : x));
        return ok(collectGarbage({ ...doc, repos }));
      },
      () => ({ repoId }),
      o,
    );
    if (!r.ok) return r;
    const view = this.#repoView(repoId);
    if (view.ok || before === undefined) return view;
    // An unfavourited repository that no workspace lists is forgotten; report what it was.
    return ok({
      id: before.id,
      path: before.path,
      ...(before.alias === undefined ? {} : { alias: before.alias }),
      name: before.alias ?? (baseName(before.path) || before.path),
      favourite,
    });
  }

  /** Sets (or with `null` clears) the display name of a repository. Err `NotFound`, `InvalidArgument`. */
  async setAlias(
    repoId: string,
    alias: string | null,
    o?: CallOptions,
  ): AsyncResult<WorkspaceRepo> {
    let value: string | undefined;
    if (alias !== null) {
      const n = validName(alias);
      if (!n.ok) return n;
      value = n.value;
    }
    const r = await this.#change(
      'updated',
      (doc) => {
        const rec = doc.repos.find((x) => x.id === repoId);
        if (rec === undefined) return err(notFound('repo', repoId));
        const next: Mutable<RepoRecord> = { ...rec };
        if (value === undefined) delete next.alias;
        else next.alias = value;
        return ok({ ...doc, repos: doc.repos.map((x) => (x.id === repoId ? next : x)) });
      },
      () => ({ repoId }),
      o,
    );
    if (!r.ok) return r;
    return this.#repoView(repoId);
  }

  /**
   * Imports a VS Code `.code-workspace` file as a workspace named after the file. Importing the
   * same file again refreshes that workspace. Folders inside a repository map to the repository;
   * missing folders, non-repositories and remote entries are reported in `skipped`.
   *
   * @returns Err `InvalidArgument`, `NotFound` (the file), `ParseError`, `Io`, `Cancelled`.
   */
  async importCodeWorkspace(path: string, o?: CallOptions): AsyncResult<SyncResult> {
    const abs = absolute(path);
    if (!abs.ok) return abs;
    const stat = await this.#deps.fs.stat(abs.value, o);
    if (!stat.ok) return stat;
    if (stat.value === null) {
      return err(
        fail('NotFound', 'path.missing', 'The file {path} does not exist.', { path: abs.value }),
      );
    }
    if (stat.value.kind !== 'file' || stat.value.size > MAX_CODE_WORKSPACE_LENGTH * 4) {
      return err(
        fail(
          'InvalidArgument',
          'codeWorkspace.notFile',
          'The path {path} is not a workspace file.',
          {
            path: abs.value,
          },
        ),
      );
    }
    const text = await this.#deps.fs.readText(abs.value, o);
    if (!text.ok) return text;
    const parsed = parseCodeWorkspace(text.value, abs.value);
    if (!parsed.ok) return parsed;
    const skipped: SyncSkipped[] = parsed.value.skipped.map((s) => ({
      path: s.entry,
      reason: s.reason,
    }));
    const roots = await mapPool(
      parsed.value.folders,
      checkConcurrency,
      (folder) => findRepositoryRoot(this.#deps.fs, folder.path, o),
      o?.signal,
    );
    const aborted = abortedError(o);
    if (aborted !== undefined) return err(aborted);
    const entries: SyncEntry[] = [];
    const seen = new Set<string>();
    for (const [i, folder] of parsed.value.folders.entries()) {
      const slot = roots[i];
      if (slot?.ran !== true) continue;
      const root = slot.value;
      if (!root.ok) {
        const code = root.error.code;
        if (code === 'Cancelled' || code === 'Timeout') return root;
        skipped.push({
          path: folder.path,
          reason:
            code === 'NotFound'
              ? 'missing'
              : code === 'NotARepository'
                ? 'notARepository'
                : 'unreadable',
        });
        continue;
      }
      const key = pathKeyOf(root.value.path);
      if (seen.has(key)) {
        skipped.push({ path: folder.path, reason: 'duplicate' });
        continue;
      }
      seen.add(key);
      entries.push({
        path: root.value.path,
        ...(folder.name !== undefined && pathKeyOf(folder.path) === key
          ? { alias: folder.name }
          : {}),
      });
    }
    return this.#sync(
      { kind: 'codeWorkspace', source: abs.value, name: codeWorkspaceName(abs.value) },
      entries,
      skipped,
      false,
      o,
    );
  }

  /**
   * Creates or refreshes a workspace that contains every repository found below `path`
   * (see {@link scanForRepositories} for what is searched).
   *
   * @returns Err `InvalidArgument`, `NotFound`, `Io`, `Cancelled`.
   */
  async syncFolder(path: string, opts: ScanOptions = {}): AsyncResult<SyncResult> {
    const abs = absolute(path);
    if (!abs.ok) return abs;
    const scan = await scanForRepositories(this.#deps.fs, abs.value, opts);
    if (!scan.ok) return scan;
    const name = baseName(abs.value) || abs.value;
    return this.#sync(
      { kind: 'folder', source: abs.value, name },
      scan.value.repos.map((r) => ({ path: r.path })),
      [],
      scan.value.truncated,
      callOf(opts),
    );
  }

  /** Re-reads the source of a synced workspace. Err `PreconditionFailed` (`notSynced`) for a manual one. */
  async refresh(workspaceId: string, o?: CallOptions): AsyncResult<SyncResult> {
    const ws = this.#slot.value.workspaces.find((w) => w.id === workspaceId);
    if (ws === undefined) return err(notFound('workspace', workspaceId));
    if (ws.kind === 'manual' || ws.source === undefined) {
      return err(
        fail(
          'PreconditionFailed',
          'workspace.notSynced',
          'The workspace {id} has no source to refresh.',
          { id: ws.id },
          {
            reason: 'notSynced',
          },
        ),
      );
    }
    return ws.kind === 'folder'
      ? this.syncFolder(ws.source, o)
      : this.importCodeWorkspace(ws.source, o);
  }

  /**
   * Points a repository at its new location after the folder moved (F-029). Every workspace that
   * lists the repository follows.
   *
   * @returns Err `NotFound` (repository, or the new folder), `NotARepository`, `InvalidArgument`
   *   (relative path), `PreconditionFailed` (`alreadyExists`: another record has that path).
   */
  async relocate(repoId: string, newPath: string, o?: CallOptions): AsyncResult<WorkspaceRepo> {
    const abs = absolute(newPath);
    if (!abs.ok) return abs;
    if (!this.#slot.value.repos.some((r) => r.id === repoId)) return err(notFound('repo', repoId));
    const stat = await this.#deps.fs.stat(abs.value, o);
    if (!stat.ok) return stat;
    if (stat.value === null) {
      return err(
        fail('NotFound', 'path.missing', 'The folder {path} does not exist.', { path: abs.value }),
      );
    }
    const kind = await detectRepository(this.#deps.fs, abs.value, o);
    if (!kind.ok) return kind;
    if (kind.value === null) {
      return err(
        fail('NotARepository', 'path.notRepository', 'The folder {path} is not a repository.', {
          path: abs.value,
        }),
      );
    }
    const r = await this.#change(
      'relocated',
      (doc) => {
        if (!doc.repos.some((x) => x.id === repoId)) return err(notFound('repo', repoId));
        const other = repoByPath(doc, abs.value);
        if (other !== undefined && other.id !== repoId) {
          return err(
            fail(
              'PreconditionFailed',
              'repo.pathTaken',
              'Another repository already uses {path}.',
              {
                path: abs.value,
              },
              { reason: 'alreadyExists' },
            ),
          );
        }
        return ok({
          ...doc,
          repos: doc.repos.map((x) => (x.id === repoId ? { ...x, path: abs.value } : x)),
        });
      },
      () => ({ repoId }),
      o,
    );
    if (!r.ok) return r;
    return this.#repoView(repoId);
  }

  /**
   * Runs `action` over the repositories of a workspace (see {@link runBulk}). Progress is
   * reported to `o.onProgress` and as `workspaces.bulk` events.
   *
   * @returns Err `NotFound` (workspace), `Unsupported` (service not provided), `Cancelled`; failures
   *   of single repositories are items of the result.
   */
  async bulk(
    action: BulkAction,
    workspaceId: string,
    o: BulkOptions = {},
  ): AsyncResult<BulkResult> {
    const sessions = this.#deps.sessions;
    if (sessions === undefined) {
      return err(fail('Unsupported', 'bulk.unsupported', 'Bulk actions are not available.'));
    }
    const ws = await this.get(workspaceId, o);
    if (!ws.ok) return ws;
    const onProgress = o.onProgress;
    return runBulk(
      {
        sessions,
        fs: this.#deps.fs,
        clock: this.#deps.clock,
        ...(this.#deps.fetch === undefined ? {} : { fetch: this.#deps.fetch }),
        ...(this.#deps.pull === undefined ? {} : { pull: this.#deps.pull }),
        ...(this.#deps.concurrency === undefined ? {} : { concurrency: this.#deps.concurrency }),
      },
      ws.value,
      action,
      {
        ...o,
        onProgress: (e) => {
          this.events.emit('workspaces.bulk', e);
          onProgress?.(e);
        },
      },
    );
  }

  // -----------------------------------------------------------------------------------------

  #manual(workspaceId: string): Result<undefined> {
    const ws = this.#slot.value.workspaces.find((w) => w.id === workspaceId);
    if (ws === undefined) return err(notFound('workspace', workspaceId));
    if (ws.kind !== 'manual') return err(synced(ws.id));
    return ok(undefined);
  }

  #repoView(repoId: string): Result<WorkspaceRepo> {
    const doc = this.#slot.value;
    const rec = doc.repos.find((r) => r.id === repoId);
    if (rec === undefined) return err(notFound('repo', repoId));
    return ok({
      id: rec.id,
      path: rec.path,
      ...(rec.alias === undefined ? {} : { alias: rec.alias }),
      name: rec.alias ?? (baseName(rec.path) || rec.path),
      favourite: rec.favourite,
    });
  }

  async #change(
    reason: WorkspaceChangeReason,
    fn: (doc: WorkspacesDocument) => Result<WorkspacesDocument>,
    event: () => { readonly workspaceId?: string; readonly repoId?: string },
    o?: CallOptions,
  ): AsyncResult<boolean> {
    if (!this.#loaded) await this.#slot.load(o);
    const r = await this.#slot.update(fn, o);
    if (r.ok && r.value) this.events.emit('workspaces.changed', { reason, ...event() });
    return r;
  }

  async #sync(
    spec: {
      readonly kind: 'folder' | 'codeWorkspace';
      readonly source: string;
      readonly name: string;
    },
    entries: readonly SyncEntry[],
    skipped: SyncSkipped[],
    truncated: boolean,
    o?: CallOptions,
  ): AsyncResult<SyncResult> {
    let outcome: ReturnType<typeof reconcileSynced> | undefined;
    const r = await this.#change(
      'synced',
      (doc) => {
        const next = reconcileSynced(doc, spec, entries, this.#deps.clock.now(), truncated);
        if (next.created && next.doc.workspaces.length > MAX_WORKSPACES) return err(limit());
        outcome = next;
        return ok(next.doc);
      },
      () => ({ ...(outcome === undefined ? {} : { workspaceId: outcome.workspaceId }) }),
      o,
    );
    if (!r.ok) return r;
    if (outcome === undefined)
      return err(
        AppError.create({
          code: 'Internal',
          message: {
            key: 'error.workspaces.unexpected',
            fallback: 'An unexpected error occurred.',
          },
        }),
      );
    const ws = await this.get(outcome.workspaceId);
    if (!ws.ok) return ws;
    const offered = new Set(entries.map((e) => pathKeyOf(e.path)));
    for (const p of ws.value.excluded) {
      if (offered.has(pathKeyOf(p))) skipped.push({ path: p, reason: 'excluded' });
    }
    return ok({
      workspace: ws.value,
      created: outcome.created,
      added: outcome.added.length,
      removed: outcome.removed.length,
      skipped,
      truncated,
    });
  }

  async #checkMissing(doc: WorkspacesDocument, o?: CallOptions): AsyncResult<Map<string, boolean>> {
    const used = new Set(doc.workspaces.flatMap((w) => w.repoIds));
    const repos = doc.repos.filter((r) => used.has(r.id));
    const slots = await mapPool(
      repos,
      clampConcurrency(checkConcurrency, checkConcurrency),
      async (r) => {
        const s = await this.#deps.fs.stat(r.path, o);
        if (!s.ok) {
          if (s.error.code === 'Cancelled' || s.error.code === 'Timeout') return s;
          return ok(false); // unreadable (permissions): not known to be missing
        }
        return ok(s.value?.kind !== 'directory');
      },
      o?.signal,
    );
    const aborted = abortedError(o);
    if (aborted !== undefined) return err(aborted);
    const out = new Map<string, boolean>();
    for (const [i, r] of repos.entries()) {
      const slot = slots[i];
      if (slot?.ran !== true) continue;
      if (!slot.value.ok) return slot.value;
      out.set(r.id, slot.value.value);
    }
    return ok(out);
  }
}

function taken(name: string): AppError {
  return fail(
    'PreconditionFailed',
    'name.taken',
    'A workspace named {name} already exists.',
    { name },
    {
      reason: 'alreadyExists',
    },
  );
}

function limit(): AppError {
  return fail('PreconditionFailed', 'limit', 'There are too many workspaces.', undefined, {
    reason: 'limit',
  });
}

function synced(id: string): AppError {
  return fail(
    'PreconditionFailed',
    'workspace.synced',
    'The repositories of workspace {id} come from its source; refresh it instead.',
    { id },
    { reason: 'syncedWorkspace' },
  );
}
