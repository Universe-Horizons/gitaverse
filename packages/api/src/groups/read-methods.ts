/**
 * The read method group (Facade over the query services): repositories, graph, refs, status,
 * diffs, commits, history, blobs, config, avatars, `app.*`; and the events `repo.changed`,
 * `graph.replaced`, `graph.progress`, `registry.changed` and `log`.
 */
import {
  type AvatarService,
  BlobService,
  CommitDetailsService,
  CommitGraphMaintenance,
  CommitGraphService,
  CommitSearchService,
  DiffService,
  DomainGraphLayout,
  FileHistoryService,
  RefsService,
  StatusService,
  avatarColor,
  initialsOf,
  type AvatarRef,
  type RepositoryRegistry,
  type RepositorySession,
} from '@git-averse/application';
import type { Oid } from '@git-averse/domain';
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Release,
  type Result,
  type TimerSource,
} from '@git-averse/kernel';
import type { ConfigPort } from '@git-averse/ports';

import { dto } from '../dto.js';
import { defineMethod, type EventSink, type TypedMethodGroup } from '../method-group.js';
import type { DoctorCheck } from '../schemas/common.js';
import { API_PROTOCOL_VERSION, schemas } from '../schemas/methods.js';

import {
  parseAll,
  repoNotOpen,
  toCommitQuery,
  toDiffOptions,
  toDiffSpec,
  toFilters,
  toOid,
  toPath,
  toRefName,
  toRepoId,
  toRevspec,
} from './conversions.js';
import type { LogSource } from './log-events.js';

/** The query services the read group uses. */
export interface ReadServices {
  readonly graph: CommitGraphService;
  readonly refs: RefsService;
  readonly status: StatusService;
  readonly diff: DiffService;
  readonly details: CommitDetailsService;
  readonly search: CommitSearchService;
  readonly history: FileHistoryService;
  readonly blob: BlobService;
}

/** The registry operations the read group uses. */
export type ReadRegistry = Pick<RepositoryRegistry, 'open' | 'get' | 'close' | 'list' | 'events'>;

/** Defaults of `graph.open` and `blob.read` when the client leaves them out. */
export interface ReadDefaults {
  /** Commits of the first graph page (default 2000, GitKraken's default). */
  readonly initialLimit?: number;
  readonly order?: 'topo' | 'date' | 'auto';
  readonly compact?: boolean;
  /** Byte cap of `blob.read` (default 8 MiB). */
  readonly blobMaxBytes?: number;
}

/** Collaborators of {@link readMethods}. */
export interface ReadDeps {
  readonly registry: ReadRegistry;
  readonly clock: TimerSource;
  readonly logger: Logger;
  /** Name and version reported by `app.version`. */
  readonly app: { readonly name?: string; readonly version: string };
  /**
   * Shared query services. Missing ones are created by the group (a created
   * `CommitGraphService` uses the domain lane layout and is disposed when the server stops).
   */
  readonly services?: Partial<ReadServices>;
  /** Avatar resolution; without it `avatars.resolve` answers initials only (offline). */
  readonly avatars?: Pick<AvatarService, 'resolve'>;
  /** Config reader for `config.list` without a repository (global and system scopes). */
  readonly config?: Pick<ConfigPort, 'list'>;
  /** Host checks reported by `app.doctor` (git installation, watcher backend, ...). */
  readonly doctor?: (o: CallOptions) => AsyncResult<readonly DoctorCheck[]>;
  /** Source of `log` events (e.g. a {@link LogEventSink} added to the host's logger). */
  readonly logs?: LogSource;
  readonly defaults?: ReadDefaults;
}

/** Names of the read group's methods. */
export const readMethodNames = [
  'app.version',
  'app.doctor',
  'repos.open',
  'repos.close',
  'repos.list',
  'graph.open',
  'graph.rows',
  'graph.loadMore',
  'graph.setFilters',
  'graph.close',
  'refs.list',
  'refs.enrich',
  'status.get',
  'diff.summary',
  'diff.file',
  'diff.combinedSummary',
  'commit.details',
  'commits.search',
  'history.file',
  'blob.read',
  'blob.info',
  'config.list',
  'avatars.resolve',
] as const;
export type ReadMethodName = (typeof readMethodNames)[number];

/** Names of the read group's events. */
export const readEventNames = [
  'repo.changed',
  'graph.replaced',
  'graph.progress',
  'registry.changed',
  'log',
] as const;

const defaultBlobMaxBytes = 8 * 1024 * 1024;
const defaultInitialLimit = 2000;

function makeServices(deps: ReadDeps): { services: ReadServices; ownsGraph: boolean } {
  const given = deps.services ?? {};
  const common = { clock: deps.clock, logger: deps.logger };
  const refs = given.refs ?? new RefsService(common);
  const status = given.status ?? new StatusService(common);
  const diff = given.diff ?? new DiffService(common);
  const graph =
    given.graph ??
    new CommitGraphService({
      layout: DomainGraphLayout.factory(deps.clock),
      maintenance: new CommitGraphMaintenance(),
      clock: deps.clock,
      logger: deps.logger,
      refs,
      status,
    });
  return {
    services: {
      graph,
      refs,
      status,
      diff,
      details: given.details ?? new CommitDetailsService({ ...common, refs, diffs: diff }),
      search: given.search ?? new CommitSearchService(common),
      history: given.history ?? new FileHistoryService(common),
      blob: given.blob ?? new BlobService(common),
    },
    ownsGraph: given.graph === undefined,
  };
}

function badWindow(max: number): AppError {
  return AppError.create({
    code: 'InvalidArgument',
    message: {
      key: 'error.api.rowsWindow',
      fallback: 'At most {max} rows can be read at once.',
      params: { max },
    },
    details: { fields: ['to'], max },
  });
}

function unsupported(key: string, fallback: string): AppError {
  return AppError.create({ code: 'Unsupported', message: { key, fallback } });
}

function graphHandleUnknown(handle: string): AppError {
  return AppError.create({
    code: 'NotFound',
    message: {
      key: 'error.api.graphHandle',
      fallback: 'Graph {handle} was not opened through the API.',
      params: { handle },
    },
  });
}

/**
 * The read method group. Repository-scoped events go to the connections that opened the
 * repository with `repos.open`; `registry.changed` and `log` go to everyone.
 *
 * `graph.progress` is forwarded for handles opened through the API once `graph.open` (or
 * `graph.setFilters`) has answered: the answer itself carries the first page's progress.
 */
export function readMethods(deps: ReadDeps): TypedMethodGroup<ReadMethodName> {
  const { registry } = deps;
  const { services, ownsGraph } = makeServices(deps);
  const { graph } = services;
  const defaults = deps.defaults ?? {};
  /** Graph handle id -> repository id, for handles opened through this group. */
  const handles = new Map<string, string>();
  const m = schemas.methods;

  const sessionOf = (repoId: string): Result<RepositorySession> => {
    const id = toRepoId(repoId);
    if (!id.ok) return id;
    const s = registry.get(id.value);
    return s === undefined ? repoNotOpen(repoId) : ok(s);
  };

  /** Forgets handles the service no longer knows (closed, evicted). */
  const prune = (): void => {
    for (const id of [...handles.keys()]) if (!graph.handle(id).ok) handles.delete(id);
  };

  const closeHandlesOf = (repoId: string): void => {
    for (const [h, r] of [...handles]) {
      if (r !== repoId) continue;
      graph.close(h);
      handles.delete(h);
    }
  };

  const summaryOf = (repoId: string) => registry.list().find((s) => s.id === repoId);

  const defaultChecks = (): DoctorCheck[] => {
    const checks: DoctorCheck[] = [];
    for (const summary of registry.list()) {
      const s = registry.get(summary.id);
      if (s === undefined) continue;
      const caps = s.engine.capabilities;
      checks.push({
        id: `git:${summary.id}`,
        ok: true,
        message: {
          key: 'doctor.git',
          fallback: 'git {version} at {executable}',
          params: { version: caps.version.raw, executable: caps.executable },
        },
        details: {
          version: caps.version.raw,
          executable: caps.executable,
          aheadBehindFormat: caps.aheadBehindFormat,
          reftable: caps.reftable,
          fsmonitorBuiltin: caps.fsmonitorBuiltin,
          sparseCone: caps.sparseCone,
        },
      });
    }
    return checks;
  };

  const resolveAvatar = async (
    identity: { name: string; email: string },
    o: CallOptions,
  ): AsyncResult<AvatarRef> => {
    if (deps.avatars !== undefined) return deps.avatars.resolve(identity, o);
    return ok({ kind: 'initials', initials: initialsOf(identity), color: avatarColor(identity) });
  };

  const methods = {
    'app.version': defineMethod(m['app.version'], () =>
      Promise.resolve(
        ok({
          name: deps.app.name ?? 'git-averse',
          version: deps.app.version,
          protocol: API_PROTOCOL_VERSION,
        }),
      ),
    ),

    'app.doctor': defineMethod(m['app.doctor'], async (ctx) => {
      const checks =
        deps.doctor === undefined ? ok(defaultChecks()) : await deps.doctor(ctx.options);
      if (!checks.ok) return checks;
      return ok({
        version: deps.app.version,
        protocol: API_PROTOCOL_VERSION,
        sessions: registry.list().map(dto.repoSummary),
        checks: checks.value.map((c) => ({ ...c })),
      });
    }),

    'repos.open': defineMethod(m['repos.open'], async (ctx, p) => {
      const opened = await registry.open(p.path, {
        ...ctx.options,
        ...(p.visibility === undefined ? {} : { visibility: p.visibility }),
      });
      if (!opened.ok) return opened;
      const s = opened.value;
      ctx.watchRepo(s.id);
      const summary = summaryOf(s.id);
      return ok({
        repoId: s.id,
        info: dto.repository(s.info, s.id),
        ...(summary === undefined ? {} : { summary: dto.repoSummary(summary) }),
      });
    }),

    'repos.close': defineMethod(m['repos.close'], async (ctx, p) => {
      const id = toRepoId(p.repoId);
      if (!id.ok) return id;
      ctx.unwatchRepo(p.repoId);
      closeHandlesOf(p.repoId);
      await registry.close(id.value, ctx.options);
      return ok(null);
    }),

    'repos.list': defineMethod(m['repos.list'], () =>
      Promise.resolve(ok({ repos: registry.list().map(dto.repoSummary) })),
    ),

    'graph.open': defineMethod(m['graph.open'], async (ctx, p) => {
      const s = sessionOf(p.repoId);
      if (!s.ok) return s;
      const filters = toFilters(p.filters);
      if (!filters.ok) return filters;
      let pinned: Oid | undefined;
      if (p.layout?.pinnedBranchTip !== undefined) {
        const tip = toOid(p.layout.pinnedBranchTip);
        if (!tip.ok) return tip;
        pinned = tip.value;
      }
      const opened = await graph.open(
        s.value,
        {
          initialLimit: p.initialLimit ?? defaults.initialLimit ?? defaultInitialLimit,
          filters: filters.value,
          order: p.order ?? defaults.order ?? 'auto',
          layout: {
            compact: p.layout?.compact ?? defaults.compact ?? false,
            ...(pinned === undefined ? {} : { pinnedBranchTip: pinned }),
            ...(p.layout?.maxLanes === undefined ? {} : { maxLanes: p.layout.maxLanes }),
          },
        },
        ctx.options,
      );
      if (!opened.ok) return opened;
      prune();
      handles.set(opened.value.id, s.value.id);
      return ok(dto.graphHandle(opened.value, s.value.id));
    }),

    'graph.rows': defineMethod(m['graph.rows'], (ctx, p) => {
      if (p.to - p.from > ctx.limits.maxWindowRows) {
        return Promise.resolve(err(badWindow(ctx.limits.maxWindowRows)));
      }
      const rows = graph.rows(p.handle, p.from, p.to);
      return Promise.resolve(rows.ok ? ok(dto.graphRows(rows.value)) : rows);
    }),

    'graph.loadMore': defineMethod(m['graph.loadMore'], async (ctx, p) => {
      const r = await graph.loadMore(p.handle, p.count, ctx.options);
      return r.ok ? ok({ total: r.value.total, complete: r.value.complete }) : r;
    }),

    'graph.setFilters': defineMethod(m['graph.setFilters'], async (ctx, p) => {
      const repoId = handles.get(p.handle);
      if (repoId === undefined) {
        const known = graph.handle(p.handle);
        return err(known.ok ? graphHandleUnknown(p.handle) : known.error);
      }
      const filters = toFilters(p.filters);
      if (!filters.ok) return filters;
      const next = await graph.setFilters(p.handle, filters.value, ctx.options);
      if (!next.ok) return next;
      handles.delete(p.handle);
      handles.set(next.value.id, repoId);
      return ok(dto.graphHandle(next.value, repoId));
    }),

    'graph.close': defineMethod(m['graph.close'], (_ctx, p) => {
      graph.close(p.handle);
      handles.delete(p.handle);
      return Promise.resolve(ok(null));
    }),

    'refs.list': defineMethod(m['refs.list'], async (ctx, p) => {
      const s = sessionOf(p.repoId);
      if (!s.ok) return s;
      const r = await services.refs.list(s.value, ctx.options);
      return r.ok ? ok(dto.refsView(r.value)) : r;
    }),

    'refs.enrich': defineMethod(m['refs.enrich'], async (ctx, p) => {
      const s = sessionOf(p.repoId);
      if (!s.ok) return s;
      const names = parseAll(p.refs, toRefName);
      if (!names.ok) return names;
      const r = await services.refs.enrichVisible(s.value, names.value, ctx.options);
      return r.ok ? ok(null) : r;
    }),

    'status.get': defineMethod(m['status.get'], async (ctx, p) => {
      const s = sessionOf(p.repoId);
      if (!s.ok) return s;
      const r = await services.status.get(s.value, ctx.options);
      return r.ok ? ok(dto.status(r.value)) : r;
    }),

    'diff.summary': defineMethod(m['diff.summary'], async (ctx, p) => {
      const s = sessionOf(p.repoId);
      if (!s.ok) return s;
      const spec = toDiffSpec(p.spec);
      if (!spec.ok) return spec;
      const r = await services.diff.summary(
        s.value,
        spec.value,
        toDiffOptions(p.options),
        ctx.options,
      );
      return r.ok ? ok(dto.diff(r.value)) : r;
    }),

    'diff.file': defineMethod(m['diff.file'], async (ctx, p) => {
      const s = sessionOf(p.repoId);
      if (!s.ok) return s;
      const spec = toDiffSpec(p.spec);
      if (!spec.ok) return spec;
      const path = toPath(p.path);
      if (!path.ok) return path;
      const { intraline, ...rest } = p.options ?? {};
      const opts = { ...toDiffOptions(rest), ...(intraline === undefined ? {} : { intraline }) };
      const r = await services.diff.file(s.value, spec.value, path.value, opts, ctx.options);
      return r.ok ? ok(dto.fileDiff(r.value)) : r;
    }),

    'diff.combinedSummary': defineMethod(m['diff.combinedSummary'], async (ctx, p) => {
      const s = sessionOf(p.repoId);
      if (!s.ok) return s;
      const oids = parseAll(p.oids, toOid);
      if (!oids.ok) return oids;
      const r = await services.diff.combinedSummary(
        s.value,
        oids.value,
        { ...toDiffOptions(p.options), includeWip: p.includeWip },
        ctx.options,
      );
      return r.ok ? ok(dto.diff(r.value)) : r;
    }),

    'commit.details': defineMethod(m['commit.details'], async (ctx, p) => {
      const s = sessionOf(p.repoId);
      if (!s.ok) return s;
      const oid = toOid(p.oid);
      if (!oid.ok) return oid;
      const r = await services.details.get(s.value, oid.value, ctx.options);
      return r.ok ? ok(dto.commitDetails(r.value)) : r;
    }),

    'commits.search': defineMethod(m['commits.search'], async (ctx, p) => {
      const s = sessionOf(p.repoId);
      if (!s.ok) return s;
      const q = toCommitQuery(p.query);
      if (!q.ok) return q;
      const r = await services.search.search(s.value, q.value, p.cursor, p.limit, ctx.options);
      if (!r.ok) return r;
      return ok({
        items: r.value.items.map(dto.commitSummary),
        ...(r.value.next === undefined ? {} : { next: r.value.next }),
      });
    }),

    'history.file': defineMethod(m['history.file'], async (ctx, p) => {
      const s = sessionOf(p.repoId);
      if (!s.ok) return s;
      const path = toPath(p.path);
      if (!path.ok) return path;
      const r = await services.history.page(s.value, path.value, p.cursor, p.limit, ctx.options);
      if (!r.ok) return r;
      return ok({
        items: r.value.items.map(dto.fileHistoryEntry),
        ...(r.value.next === undefined ? {} : { next: r.value.next }),
      });
    }),

    'blob.read': defineMethod(m['blob.read'], async (ctx, p) => {
      const s = sessionOf(p.repoId);
      if (!s.ok) return s;
      const rev = toRevspec(p.rev);
      if (!rev.ok) return rev;
      const path = toPath(p.path);
      if (!path.ok) return path;
      const maxBytes = p.maxBytes ?? defaults.blobMaxBytes ?? defaultBlobMaxBytes;
      const r = await services.blob.read(s.value, rev.value, path.value, { maxBytes }, ctx.options);
      return r.ok ? ok(dto.blob(r.value)) : r;
    }),

    'blob.info': defineMethod(m['blob.info'], async (ctx, p) => {
      const s = sessionOf(p.repoId);
      if (!s.ok) return s;
      const rev = toRevspec(p.rev);
      if (!rev.ok) return rev;
      const path = toPath(p.path);
      if (!path.ok) return path;
      const r = await s.value.engine.blob.info(s.value.info, rev.value, path.value, ctx.options);
      return r.ok ? ok(dto.blobInfo(r.value)) : r;
    }),

    'config.list': defineMethod(m['config.list'], async (ctx, p) => {
      let r;
      if (p.repoId !== undefined) {
        const s = sessionOf(p.repoId);
        if (!s.ok) return s;
        r = await s.value.engine.config.list(s.value.info, ctx.options);
      } else if (deps.config !== undefined) {
        r = await deps.config.list(null, ctx.options);
      } else {
        const any = registry.list()[0];
        const s = any === undefined ? undefined : registry.get(any.id);
        if (s === undefined) {
          return err(
            unsupported(
              'error.api.configNoRepo',
              'Open a repository to read the git configuration.',
            ),
          );
        }
        r = await s.engine.config.list(null, ctx.options);
      }
      return r.ok ? ok({ entries: r.value.map(dto.configEntry) }) : r;
    }),

    'avatars.resolve': defineMethod(m['avatars.resolve'], async (ctx, p) => {
      const resolved = await Promise.all(p.identities.map((i) => resolveAvatar(i, ctx.options)));
      const avatars = [];
      for (const r of resolved) {
        if (!r.ok) return r;
        avatars.push(dto.avatar(r.value));
      }
      return ok({ avatars });
    }),
  };

  const start = (sink: EventSink): Release => {
    const releases: Release[] = [];
    const sessions = new Map<string, Release>();
    const watch = (s: RepositorySession): void => {
      if (sessions.has(s.id)) return;
      const repoId: string = s.id;
      sessions.set(
        repoId,
        s.events.on('repo.changed', (e) => {
          sink.emit(
            'repo.changed',
            { repoId, areas: [...e.areas], generations: { ...e.generations }, cause: e.cause },
            { repoId },
          );
        }),
      );
    };
    for (const summary of registry.list()) {
      const s = registry.get(summary.id);
      if (s !== undefined) watch(s);
    }
    releases.push(
      registry.events.on('repo.opened', ({ summary }) => {
        const s = registry.get(summary.id);
        if (s !== undefined) watch(s);
        sink.emit('registry.changed', { kind: 'opened', summary: dto.repoSummary(summary) });
      }),
      registry.events.on('repo.closed', ({ id }) => {
        sessions.get(id)?.release();
        sessions.delete(id);
        closeHandlesOf(id);
        sink.emit('registry.changed', { kind: 'closed', repoId: id });
      }),
      graph.events.on('graph.replaced', (e) => {
        const repoId = handles.get(e.old);
        if (repoId === undefined) return;
        handles.set(e.new.id, repoId);
        prune();
        sink.emit(
          'graph.replaced',
          {
            repoId,
            old: e.old,
            new: dto.graphHandle(e.new, repoId),
            anchors: [...e.anchorMap].map(([oid, row]) => ({ oid, row })),
          },
          { repoId },
        );
      }),
      graph.events.on('graph.progress', (e) => {
        const repoId = handles.get(e.handle);
        if (repoId === undefined) return;
        sink.emit(
          'graph.progress',
          { repoId, handle: e.handle, loaded: e.loaded, complete: e.complete },
          { repoId },
        );
      }),
    );
    if (deps.logs !== undefined) {
      releases.push(
        deps.logs.on((record) => {
          sink.emit('log', dto.logRecord(record));
        }),
      );
    }
    return {
      release: () => {
        for (const r of releases.splice(0)) r.release();
        for (const r of sessions.values()) r.release();
        sessions.clear();
        handles.clear();
        if (ownsGraph) graph.dispose();
      },
    };
  };

  const events = Object.fromEntries(readEventNames.map((e) => [e, schemas.events[e]]));
  return { name: 'read', methods, events, start };
}
