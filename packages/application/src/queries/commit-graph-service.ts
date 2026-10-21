/**
 * `CommitGraphService` (F-001, F-002, F-007, F-012, F-013): the commit graph as immutable,
 * windowed handles over the columnar store and the lane layout.
 */
import {
  RefDecorator,
  RefVisibility,
  SyntheticRows,
  nullOid,
  resolveGraphQuery,
  type DecorationProvider,
  type GraphFilters,
  type HeadState,
  type LaneLayoutOptions,
  type Oid,
  type Ref,
  type Revspec,
  type RowLabel,
  type SyntheticRow,
  type ChangeArea,
  type ColumnarBatch,
  type Generations,
} from '@git-averse/domain';
import {
  AppError,
  EventBus,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Release,
  type Result,
  type TimerSource,
} from '@git-averse/kernel';
import type { GraphQuery } from '@git-averse/ports';

import type { CommitGraphMaintenance } from '../session/index.js';

import type { GraphLayoutFactory } from './domain-graph-layout.js';
import { GraphModel, storeBatches } from './graph-model.js';
import {
  buildRows,
  locate,
  placeSynthetic,
  viewLength,
  viewOfStore,
  type GraphRowsView,
  type Placement,
} from './graph-rows.js';
import { appError, invalidArgument, scoped } from './internal/call.js';
import { RefsService, type RefsView } from './refs-service.js';
import type { StatusSession } from './session-view.js';
import { StatusService } from './status-service.js';

/** Identifies a graph handle (`graph-<n>`); plain text so it crosses the API boundary as is. */
export type GraphHandleId = string;

/**
 * An immutable view of the graph at one refs generation. `total` (view rows: commits laid out
 * plus synthetic rows) and `complete` are the values when the handle was returned; `loadMore`
 * reports newer ones.
 */
export interface GraphHandle {
  readonly id: GraphHandleId;
  readonly refsGeneration: number;
  readonly total: number;
  /** Every commit of the walk is loaded and laid out. */
  readonly complete: boolean;
  readonly order: 'topo' | 'date';
  /** Whether the repository had a commit-graph when the walk order was chosen. */
  readonly commitGraph: 'present' | 'absent';
}

/** Options of {@link CommitGraphService.open}. */
export interface GraphOpenOptions {
  /** Commits of the first page (F-007, GitKraken's default is 2000); a positive integer. */
  readonly initialLimit: number;
  readonly filters: GraphFilters;
  /** `'auto'`: topological with a commit-graph, date order (fast without one) otherwise. */
  readonly order: 'topo' | 'date' | 'auto';
  readonly layout: LaneLayoutOptions;
}

/** Events of {@link CommitGraphService.events}. */
export interface GraphEvents {
  /**
   * Refs, HEAD, stashes or the WIP state changed and `old` was replaced by `new`. `anchorMap`
   * gives the view row in `new` of the commits the UI is likely anchored to: the rows of the
   * last `rows()` window of `old`, every labelled commit and HEAD (those still shown).
   */
  'graph.replaced': {
    readonly old: GraphHandleId;
    readonly new: GraphHandle;
    readonly anchorMap: ReadonlyMap<Oid, number>;
  };
  /** Rows were loaded into `handle` (after `open` and after each batch of `loadMore`). */
  'graph.progress': {
    readonly handle: GraphHandleId;
    readonly loaded: number;
    readonly complete: boolean;
  };
}

/** Collaborators of {@link CommitGraphService}. */
export interface CommitGraphServiceDeps {
  /** Builds the lane layout of a store (`DomainGraphLayout.factory(clock)` by default in hosts). */
  readonly layout: GraphLayoutFactory;
  /** Commit-graph probe and background write. */
  readonly maintenance: Pick<CommitGraphMaintenance, 'ensure'>;
  readonly clock: TimerSource;
  readonly logger: Logger;
  /** Additive: shared ref and status services (new instances otherwise). */
  readonly refs?: RefsService;
  readonly status?: StatusService;
  /** Additive: badge providers of the ref labels (F-004). */
  readonly decorations?: readonly DecorationProvider[];
  /** Additive: live handles per session (default 2). */
  readonly maxLiveHandles?: number;
  /** Additive: new commits on top above which the replacement rebuilds instead (default 5000). */
  readonly fastPathMaxCommits?: number;
}

/** Largest `rows()` window. */
export const maxRowsWindow = 1000;

/** Areas whose change replaces the session's handles. */
const replacingAreaList: readonly ChangeArea[] = [
  'refs',
  'head',
  'stash',
  'index',
  'worktree',
  'opState',
];
const replacingAreas: ReadonlySet<ChangeArea> = new Set(replacingAreaList);

/** `isAncestor` checks the fast path may spend before it falls back to a rebuild. */
const maxAncestryChecks = 64;

interface HandleInit {
  readonly session: StatusSession;
  readonly model: GraphModel;
  readonly opts: GraphOpenOptions;
  readonly refsGeneration: number;
  /** The session's generations before the handle's refs were read. */
  readonly seen: Generations;
  /** Tips of this handle's walk (the resolved query's `include`). */
  readonly include: readonly Revspec[];
  readonly labels: ReadonlyMap<Oid, readonly RowLabel[]>;
  readonly synthetic: readonly SyntheticRow[];
  readonly head: HeadState;
}

interface HandleRecord extends HandleInit {
  readonly id: GraphHandleId;
  placement: { readonly laidOut: number; readonly value: Placement } | undefined;
  closed: boolean;
  supersededBy: GraphHandleId | undefined;
  window: { readonly from: number; readonly to: number } | undefined;
}

interface SessionEntry {
  readonly session: StatusSession;
  readonly live: HandleRecord[];
  readonly subscription: Release;
  readonly controller: AbortController;
  dirty: boolean;
  running: Promise<void> | undefined;
}

/** What `#resolve` reads: the refs view, the walk and the labels for some filters. */
interface Resolved {
  readonly view: RefsView;
  readonly query: GraphQuery;
  readonly labels: ReadonlyMap<Oid, readonly RowLabel[]>;
}

const idPrefix = 'graph-';

/**
 * The commit graph (Facade over the refs and status services, the graph source, the columnar
 * store and the lane layout; Immutable handle).
 *
 * - `open` probes for a commit-graph (scheduling a background write when missing) to pick the
 *   order, resolves the filters to tips under a snapshot read (refs are cached by generation),
 *   streams the first `initialLimit` commits, lays them out (time-sliced) and returns a handle.
 *   The WIP row of the session's worktree (when it has changes) and the stash rows are placed
 *   directly above the commits they hang off.
 * - `rows` is synchronous and windowed (at most {@link maxRowsWindow} rows).
 * - `loadMore` continues the walk (`skip` = commits streamed so far; tips are pinned by id, so
 *   pages join into one walk); `'all'` loads the rest. Batches loaded before a cancellation stay
 *   loaded and the handle stays usable.
 * - When refs, HEAD, stashes or the WIP state change (`repo.changed`), every current handle of
 *   the session is replaced by a new one and `graph.replaced` is emitted: when only labels or
 *   synthetic rows changed the new handle shares the walk; when the old tips are ancestors of
 *   the new ones only the new commits are walked (`log <new> ^<old>`) and put on top of a copy
 *   of the old rows; otherwise the walk is rebuilt with as many rows as before.
 * - At most `maxLiveHandles` (2) handles per session stay open: opening another closes the
 *   oldest superseded one (else the oldest). `rows` on a closed handle is `Stale`.
 */
export class CommitGraphService {
  /** `graph.replaced` and `graph.progress`. */
  readonly events = new EventBus<GraphEvents>();
  readonly #layout: GraphLayoutFactory;
  readonly #maintenance: Pick<CommitGraphMaintenance, 'ensure'>;
  readonly #clock: TimerSource;
  readonly #logger: Logger;
  readonly #refs: RefsService;
  readonly #status: StatusService;
  readonly #decorator: RefDecorator;
  readonly #maxLive: number;
  readonly #fastPathMax: number;
  readonly #handles = new Map<GraphHandleId, HandleRecord>();
  readonly #sessions = new Map<StatusSession, SessionEntry>();
  #issued = 0;

  constructor(deps: CommitGraphServiceDeps) {
    this.#layout = deps.layout;
    this.#maintenance = deps.maintenance;
    this.#clock = deps.clock;
    this.#logger = deps.logger;
    this.#refs = deps.refs ?? new RefsService({ clock: deps.clock, logger: deps.logger });
    this.#status = deps.status ?? new StatusService({ clock: deps.clock });
    this.#decorator = new RefDecorator(deps.decorations ?? []);
    this.#maxLive = Math.max(1, Math.floor(deps.maxLiveHandles ?? 2));
    this.#fastPathMax = Math.max(0, Math.floor(deps.fastPathMaxCommits ?? 5000));
  }

  /**
   * Opens a graph of `session`.
   *
   * @returns Err with `InvalidArgument` for bad options; `UnknownRevision` when a tip vanished
   *   (e.g. `gc` raced the walk); engine errors; `Cancelled`/`Timeout` (nothing is kept).
   */
  open(session: StatusSession, opts: GraphOpenOptions, o?: CallOptions): AsyncResult<GraphHandle> {
    return scoped(o, this.#clock, 'interactive', async (scope) => {
      const bad = validateOpen(opts);
      if (bad !== undefined) return bad;
      const probe = await this.#probe(session, opts.order, scope.options);
      if (!probe.ok) return probe;
      const built = await this.#build(session, opts, probe.value, opts.initialLimit, scope.options);
      if (!built.ok) return built;
      const rec = this.#register(built.value);
      this.#progress(rec);
      return ok(this.#snapshot(rec));
    });
  }

  /**
   * View rows `[from, to)` of a handle, clamped to its current length.
   *
   * @returns Err with `Stale` for a closed (or evicted) handle, `NotFound` for an id this
   *   service never issued, `InvalidArgument` for a negative or reversed window or one larger
   *   than {@link maxRowsWindow} rows.
   */
  rows(handle: GraphHandleId, from: number, to: number): Result<GraphRowsView> {
    const rec = this.#lookup(handle);
    if (!rec.ok) return rec;
    if (!Number.isSafeInteger(from) || !Number.isSafeInteger(to) || from < 0 || to < from) {
      return invalidArgument('error.graph.rowsRange', 'Invalid row window {from}..{to}.', {
        from,
        to,
      });
    }
    if (to - from > maxRowsWindow) {
      return invalidArgument('error.graph.rowsWindow', 'At most {max} rows can be read at once.', {
        max: maxRowsWindow,
      });
    }
    const r = rec.value;
    const placement = this.#placement(r);
    const total = r.model.laidOut + placement.rows.length;
    const f = Math.min(from, total);
    const t = Math.min(to, total);
    const built = buildRows(this.#source(r, placement), f, t);
    r.window = { from: f, to: t };
    return ok({ from: f, rows: built.rows, authors: built.authors });
  }

  /**
   * Loads `count` more commits (`'all'`: the rest of the history).
   *
   * @returns the handle's new view length and completeness; Err with `Stale`/`NotFound` (see
   *   {@link rows}), `InvalidArgument` for a count that is not a positive integer, engine
   *   errors, `Cancelled`/`Timeout` (batches loaded before stay; the handle stays usable).
   */
  loadMore(
    handle: GraphHandleId,
    count: number | 'all',
    o?: CallOptions,
  ): AsyncResult<{ readonly total: number; readonly complete: boolean }> {
    return scoped(o, this.#clock, 'visible', async (scope) => {
      const found = this.#lookup(handle);
      if (!found.ok) return found;
      if (count !== 'all' && (!Number.isSafeInteger(count) || count < 1)) {
        return invalidArgument('error.graph.loadCount', 'The number of commits must be positive.');
      }
      const rec = found.value;
      const { session, model } = rec;
      const loaded = await model.run(
        () =>
          model.load(
            session.engine.graph,
            session.info,
            count === 'all' ? undefined : count,
            scope.options,
            () => {
              this.#progress(rec);
            },
          ),
        scope.signal,
      );
      if (!loaded.ok) return loaded;
      this.#progress(rec);
      const snap = this.#snapshot(rec);
      return ok({ total: snap.total, complete: snap.complete });
    });
  }

  /**
   * A new handle with `filters` (and the old handle's other options), which replaces `handle`:
   * the old one is closed once the new one is ready.
   *
   * @returns Err as {@link open}; `Stale`/`NotFound` for `handle`.
   */
  setFilters(
    handle: GraphHandleId,
    filters: GraphFilters,
    o?: CallOptions,
  ): AsyncResult<GraphHandle> {
    return scoped(o, this.#clock, 'interactive', async (scope) => {
      const found = this.#lookup(handle);
      if (!found.ok) return found;
      const old = found.value;
      const opts: GraphOpenOptions = { ...old.opts, filters };
      const built = await this.#build(
        old.session,
        opts,
        { order: old.model.order, commitGraph: old.model.commitGraph },
        opts.initialLimit,
        scope.options,
      );
      if (!built.ok) return built;
      const rec = this.#register(built.value, old);
      this.close(old.id);
      this.#progress(rec);
      return ok(this.#snapshot(rec));
    });
  }

  /** Closes a handle (idempotent; unknown ids are ignored). Later `rows` calls are `Stale`. */
  close(handle: GraphHandleId): void {
    const rec = this.#handles.get(handle);
    if (rec !== undefined) this.#closeRecord(rec);
  }

  /** The current snapshot of an open handle (additive). */
  handle(handle: GraphHandleId): Result<GraphHandle> {
    const rec = this.#lookup(handle);
    return rec.ok ? ok(this.#snapshot(rec.value)) : rec;
  }

  /** Resolves when no handle replacement is running (additive; for hosts and tests). */
  async whenIdle(): Promise<void> {
    for (;;) {
      const running = [...this.#sessions.values()]
        .map((e) => e.running)
        .filter((p): p is Promise<void> => p !== undefined);
      if (running.length === 0) return;
      await Promise.all(running);
    }
  }

  /** Closes every handle and stops listening to sessions (additive). Idempotent. */
  dispose(): void {
    for (const rec of [...this.#handles.values()]) this.#closeRecord(rec);
  }

  // --- building ------------------------------------------------------------------------------

  async #probe(
    session: StatusSession,
    order: GraphOpenOptions['order'],
    o: CallOptions,
  ): AsyncResult<{ order: 'topo' | 'date'; commitGraph: 'present' | 'absent' }> {
    const r = await this.#maintenance.ensure(session, o);
    if (!r.ok && (r.error.code === 'Cancelled' || r.error.code === 'Timeout')) return r;
    if (!r.ok) this.#logger.warn('commit-graph probe failed', { code: r.error.code });
    const present = r.ok && r.value === 'present';
    const chosen = order === 'auto' ? (present ? 'topo' : 'date') : order;
    return ok({ order: chosen, commitGraph: present ? 'present' : 'absent' });
  }

  async #resolve(
    session: StatusSession,
    filters: GraphFilters,
    order: 'topo' | 'date',
    o: CallOptions,
  ): AsyncResult<Resolved> {
    const listed = await this.#refs.list(session, o);
    if (!listed.ok) return listed;
    const view = listed.value;
    const refs: Ref[] = [...view.local, ...view.remotes.flatMap((g) => g.refs), ...view.tags];
    const query = resolveGraphQuery(filters, refs, view.head, order);
    const labels = this.#decorator.decorate(
      refs,
      view.head,
      RefVisibility.fromFilters(filters, refs, view.head),
    );
    return ok({ view, query, labels });
  }

  async #synthetic(
    session: StatusSession,
    view: RefsView,
    filters: GraphFilters,
    o: CallOptions,
  ): AsyncResult<readonly SyntheticRow[]> {
    const stashes = filters.hideStashes === true ? [] : SyntheticRows.stashes(view.stashes);
    const { info } = session;
    if (info.isBare || info.worktree === null) return ok(stashes);
    const status = await this.#status.get(session, o);
    if (!status.ok) {
      if (status.error.code === 'Cancelled' || status.error.code === 'Timeout') return status;
      this.#logger.warn('graph: status for the WIP row failed', { code: status.error.code });
      return ok(stashes);
    }
    const head = status.value.head;
    const wip = SyntheticRows.wip([
      {
        worktree: {
          path: info.worktree,
          ...(head.oid === undefined ? {} : { head: head.oid }),
          ...(head.ref === undefined ? {} : { branch: head.ref }),
          isBare: false,
          isDetached: head.kind === 'detached',
          isMain: info.gitDir === info.commonDir,
        },
        status: status.value,
      },
    ]);
    return ok([...wip, ...stashes]);
  }

  async #build(
    session: StatusSession,
    opts: GraphOpenOptions,
    probe: { readonly order: 'topo' | 'date'; readonly commitGraph: 'present' | 'absent' },
    limit: number | undefined,
    o: CallOptions,
  ): AsyncResult<HandleInit> {
    const seen = session.generations.current();
    const resolved = await this.#resolve(session, opts.filters, probe.order, o);
    if (!resolved.ok) return resolved;
    const { view, query, labels } = resolved.value;
    const model = this.#newModel(session, opts, probe, query, limit);
    const [loaded, synthetic] = await Promise.all([
      model.load(session.engine.graph, session.info, limit, o, () => undefined),
      this.#synthetic(session, view, opts.filters, o),
    ]);
    if (!loaded.ok) return loaded;
    if (!synthetic.ok) return synthetic;
    return ok({
      session,
      model,
      opts,
      refsGeneration: view.generations.refs,
      seen,
      include: query.include,
      labels,
      synthetic: synthetic.value,
      head: view.head,
    });
  }

  #newModel(
    session: StatusSession,
    opts: GraphOpenOptions,
    probe: { readonly order: 'topo' | 'date'; readonly commitGraph: 'present' | 'absent' },
    query: GraphQuery,
    limit: number | undefined,
  ): GraphModel {
    return new GraphModel({
      oidLen: session.info.objectFormat === 'sha256' ? 32 : 20,
      layout: this.#layout,
      layoutOptions: opts.layout,
      paging: { query, streamed: 0 },
      order: probe.order,
      commitGraph: probe.commitGraph,
      exhausted: query.include.length === 0,
      ...(limit === undefined ? {} : { initialCapacity: Math.min(limit, 1 << 20) }),
    });
  }

  // --- handles -------------------------------------------------------------------------------

  /** Lists a built handle as live; `replaces` is the handle it supersedes (evicted first). */
  #register(init: HandleInit, replaces?: HandleRecord): HandleRecord {
    const entry = this.#entryFor(init.session);
    this.#issued++;
    const rec: HandleRecord = {
      ...init,
      id: `${idPrefix}${String(this.#issued)}`,
      placement: undefined,
      closed: false,
      supersededBy: undefined,
      window: undefined,
    };
    this.#handles.set(rec.id, rec);
    if (replaces !== undefined) replaces.supersededBy = rec.id;
    entry.live.push(rec);
    while (entry.live.length > this.#maxLive) {
      const victim =
        entry.live.find((h) => h !== rec && h.supersededBy !== undefined) ??
        entry.live.find((h) => h !== rec);
      if (victim === undefined) break;
      this.#closeRecord(victim);
    }
    // A change that arrived while the handle was being built (before it was live, or before the
    // session was subscribed) would otherwise never replace it.
    if (init.session.generations.changedSince(init.seen, replacingAreaList)) {
      entry.dirty = true;
      this.#kick(entry);
    }
    return rec;
  }

  #entryFor(session: StatusSession): SessionEntry {
    const existing = this.#sessions.get(session);
    if (existing !== undefined) return existing;
    const live: HandleRecord[] = [];
    const entry: SessionEntry = {
      session,
      live,
      controller: new AbortController(),
      dirty: false,
      running: undefined,
      subscription: session.events.on('repo.changed', (e) => {
        if (!e.areas.some((a) => replacingAreas.has(a))) return;
        const current = this.#sessions.get(session);
        if (current === undefined) return;
        current.dirty = true;
        this.#kick(current);
      }),
    };
    this.#sessions.set(session, entry);
    return entry;
  }

  #closeRecord(rec: HandleRecord): void {
    if (rec.closed) return;
    rec.closed = true;
    this.#handles.delete(rec.id);
    const entry = this.#sessions.get(rec.session);
    if (entry === undefined) return;
    const i = entry.live.indexOf(rec);
    if (i >= 0) entry.live.splice(i, 1);
    if (entry.live.length === 0) {
      entry.subscription.release();
      entry.controller.abort(AppError.cancelled());
      this.#sessions.delete(rec.session);
    }
  }

  #lookup(id: GraphHandleId): Result<HandleRecord> {
    const rec = this.#handles.get(id);
    if (rec !== undefined) return ok(rec);
    const n = id.startsWith(idPrefix) ? Number(id.slice(idPrefix.length)) : Number.NaN;
    if (Number.isSafeInteger(n) && n >= 1 && n <= this.#issued) {
      return err(
        appError('Stale', 'error.graph.handleClosed', 'The graph view was closed or replaced.'),
      );
    }
    return err(appError('NotFound', 'error.graph.unknownHandle', 'Unknown graph view.'));
  }

  #placement(rec: HandleRecord): Placement {
    const laidOut = rec.model.laidOut;
    if (rec.placement?.laidOut === laidOut) return rec.placement.value;
    const store = rec.model.store;
    const value = placeSynthetic(rec.synthetic, (oid) => store.indexOf(oid), laidOut);
    rec.placement = { laidOut, value };
    return value;
  }

  #source(rec: HandleRecord, placement: Placement): Parameters<typeof buildRows>[0] {
    return {
      store: rec.model.store,
      lanes: rec.model.lanes,
      laidOut: rec.model.laidOut,
      labels: rec.labels,
      placement,
      nullOid: nullOid(rec.session.info.objectFormat),
    };
  }

  #snapshot(rec: HandleRecord): GraphHandle {
    const placement = this.#placement(rec);
    return {
      id: rec.id,
      refsGeneration: rec.refsGeneration,
      total: viewLength({ laidOut: rec.model.laidOut, placement }),
      complete: rec.model.complete,
      order: rec.model.order,
      commitGraph: rec.model.commitGraph,
    };
  }

  #progress(rec: HandleRecord): void {
    if (rec.closed) return;
    const snap = this.#snapshot(rec);
    this.#emit('graph.progress', { handle: rec.id, loaded: snap.total, complete: snap.complete });
  }

  #emit<K extends keyof GraphEvents>(k: K, event: GraphEvents[K]): void {
    try {
      this.events.emit(k, event);
    } catch (e: unknown) {
      // Listener exceptions are defects of the listener; the service keeps going.
      this.#logger.error('graph event listener threw', { event: k, error: e });
    }
  }

  // --- replacement ---------------------------------------------------------------------------

  #kick(entry: SessionEntry): void {
    if (entry.running !== undefined) return;
    entry.running = (async () => {
      while (entry.dirty && this.#sessions.get(entry.session) === entry) {
        entry.dirty = false;
        for (const rec of entry.live.slice()) {
          if (rec.closed || rec.supersededBy !== undefined) continue;
          try {
            await this.#replace(entry, rec);
          } catch (e: unknown) {
            this.#logger.error('graph replacement threw', { error: e });
          }
        }
      }
    })().finally(() => {
      entry.running = undefined;
      if (entry.dirty && this.#sessions.get(entry.session) === entry) this.#kick(entry);
    });
  }

  async #replace(entry: SessionEntry, old: HandleRecord): Promise<void> {
    const { session } = old;
    const o: CallOptions = { signal: entry.controller.signal, priority: 'visible' };
    const seen = session.generations.current();
    const resolved = await this.#resolve(session, old.opts.filters, old.model.order, o);
    if (!resolved.ok) {
      this.#replaceFailed(resolved.error);
      return;
    }
    const synthetic = await this.#synthetic(session, resolved.value.view, old.opts.filters, o);
    if (!synthetic.ok) {
      this.#replaceFailed(synthetic.error);
      return;
    }
    const { view, query, labels } = resolved.value;
    let model: GraphModel;
    if (sameWalk(query, old.include)) {
      if (
        sameLabels(labels, old.labels) &&
        JSON.stringify(synthetic.value) === JSON.stringify(old.synthetic)
      ) {
        // Nothing the handle shows changed: keep it (its refsGeneration stays the older one).
        return;
      }
      model = old.model;
    } else {
      const fast = await this.#fastPath(old, query, o);
      if (!fast.ok) {
        this.#replaceFailed(fast.error);
        return;
      }
      if (fast.value !== undefined) {
        model = fast.value;
      } else {
        const limit = old.model.complete
          ? undefined
          : Math.max(old.opts.initialLimit, old.model.laidOut);
        model = this.#newModel(session, old.opts, old.model, query, limit);
        const loaded = await model.load(
          session.engine.graph,
          session.info,
          limit,
          o,
          () => undefined,
        );
        if (!loaded.ok) {
          this.#replaceFailed(loaded.error);
          return;
        }
      }
    }
    // The UI closed the handle (or every handle) meanwhile: nothing to replace.
    if (old.closed || this.#sessions.get(session) !== entry) return;
    const rec = this.#register(
      {
        session,
        model,
        opts: old.opts,
        refsGeneration: view.generations.refs,
        seen,
        include: query.include,
        labels,
        synthetic: synthetic.value,
        head: view.head,
      },
      old,
    );
    const anchorMap = this.#anchors(old, rec);
    this.#emit('graph.replaced', { old: old.id, new: this.#snapshot(rec), anchorMap });
  }

  #replaceFailed(error: AppError): void {
    if (error.code === 'Cancelled') return;
    this.#logger.warn('graph replacement failed', { code: error.code });
  }

  /**
   * The fast path of a replacement: when every tip that disappeared is an ancestor of a new
   * tip, walks only the new commits and puts them above a copy of the old rows.
   *
   * @returns `undefined` when the fast path does not apply.
   */
  async #fastPath(
    old: HandleRecord,
    query: GraphQuery,
    o: CallOptions,
  ): AsyncResult<GraphModel | undefined> {
    const { session } = old;
    const oldTips = new Set<string>(old.include);
    const newTips = new Set<string>(query.include);
    const added = query.include.filter((t) => !oldTips.has(t));
    const removed = old.include.filter((t) => !newTips.has(t));
    if (
      added.length === 0 ||
      old.include.length === 0 ||
      removed.length * added.length > maxAncestryChecks ||
      old.model.paging.query.order !== query.order
    ) {
      return ok(undefined);
    }
    for (const tip of removed) {
      let reachable = false;
      for (const a of added) {
        const r = await session.engine.log.isAncestor(session.info, tip, a, o);
        if (!r.ok) return r;
        if (r.value) {
          reachable = true;
          break;
        }
      }
      if (!reachable) return ok(undefined);
    }
    // New commits: everything reachable from the new tips but not from the old ones.
    const fresh = session.engine.graph.stream(
      session.info,
      {
        ...query,
        include: added,
        exclude: [...query.exclude, ...old.include],
        limit: this.#fastPathMax + 1,
      },
      o,
    );
    const batches: ColumnarBatch[] = [];
    let count = 0;
    for await (const batch of fresh) {
      batches.push(batch);
      count += batch.count;
      if (count > this.#fastPathMax) break;
    }
    if (count > this.#fastPathMax) return ok(undefined);
    const done = await fresh.completion;
    if (!done.ok) return done;

    return old.model.run(async (): AsyncResult<GraphModel> => {
      const prior = old.model;
      const model = new GraphModel({
        oidLen: prior.store.oidLen,
        layout: this.#layout,
        layoutOptions: prior.layoutOptions,
        paging: { query: prior.paging.query, streamed: prior.paging.streamed },
        order: prior.order,
        commitGraph: prior.commitGraph,
        exhausted: prior.exhausted,
        initialCapacity: prior.store.length + count,
      });
      for (const batch of batches) model.store.append(batch);
      const copy = storeBatches(prior.store, this.#clock, o.signal);
      for (;;) {
        const next = await copy.next();
        if (next.done === true) {
          if (!next.value.ok) return next.value;
          break;
        }
        model.store.append(next.value);
      }
      const laid = await model.layOut(o);
      if (!laid.ok) return laid;
      return ok(model);
    }, o.signal);
  }

  #anchors(old: HandleRecord, rec: HandleRecord): ReadonlyMap<Oid, number> {
    const anchors = new Set<Oid>();
    const oldPlacement = this.#placement(old);
    if (old.window !== undefined) {
      const limit = Math.min(old.window.to, old.model.laidOut + oldPlacement.rows.length);
      for (let v = old.window.from; v < limit; v++) {
        const at = locate(oldPlacement, v);
        if (at.kind === 'store') anchors.add(old.model.store.oidAt(at.row));
      }
    }
    for (const oid of old.labels.keys()) anchors.add(oid);
    if (old.head.oid !== undefined) anchors.add(old.head.oid);
    const placement = this.#placement(rec);
    const map = new Map<Oid, number>();
    for (const oid of anchors) {
      const s = rec.model.store.indexOf(oid);
      if (s >= 0 && s < rec.model.laidOut) map.set(oid, viewOfStore(placement, s));
    }
    return map;
  }
}

function validateOpen(opts: GraphOpenOptions): Result<never> | undefined {
  if (!Number.isSafeInteger(opts.initialLimit) || opts.initialLimit < 1) {
    return invalidArgument(
      'error.graph.initialLimit',
      'The initial number of commits must be a positive integer.',
    );
  }
  // Callers outside the type system (the API) may pass anything.
  const order: string = opts.order;
  if (order !== 'topo' && order !== 'date' && order !== 'auto') {
    return invalidArgument('error.graph.order', 'Unknown graph order.');
  }
  const max = opts.layout.maxLanes;
  if (max !== undefined && (!Number.isSafeInteger(max) || max < 1)) {
    return invalidArgument('error.graph.maxLanes', 'The lane limit must be a positive integer.');
  }
  return undefined;
}

function sameWalk(query: GraphQuery, include: readonly Revspec[]): boolean {
  if (query.include.length !== include.length) return false;
  return query.include.every((t, i) => t === include[i]);
}

function sameLabels(
  a: ReadonlyMap<Oid, readonly RowLabel[]>,
  b: ReadonlyMap<Oid, readonly RowLabel[]>,
): boolean {
  if (a.size !== b.size) return false;
  for (const [oid, labels] of a) {
    const other = b.get(oid);
    if (other === undefined || JSON.stringify(labels) !== JSON.stringify(other)) return false;
  }
  return true;
}
