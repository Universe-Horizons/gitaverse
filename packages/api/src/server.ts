/**
 * `ApiServer` (Facade over the method groups): validates requests with zod, runs handlers with
 * a per-request `AbortSignal`, maps every outcome to an envelope (errors redacted), and fans
 * events out to the attached connections after throttling and coalescing.
 */
import type { z } from 'zod';

import { changeAreas } from '@git-averse/domain';
import {
  AbortedError,
  AppError,
  abortReason,
  invariant,
  linkSignals,
  onAbort,
  redact,
  timeoutSignal,
  type AsyncResult,
  type Logger,
  type Priority,
  type Release,
  type Result,
  type TimerSource,
} from '@git-averse/kernel';

import { dto } from './dto.js';
import type { Envelope, RequestMeta, ServerTransport } from './envelope.js';
import { EventShaper, type EventPolicy } from './internal/event-shaper.js';
import type {
  ApiLimits,
  EventScope,
  MethodGroup,
  MethodSpec,
  RequestContext,
} from './method-group.js';
import { maxWindowRowsLimit } from './schemas/methods.js';

/** Collaborators of {@link ApiServer}. */
export interface ApiServerDeps {
  readonly groups: readonly MethodGroup[];
  readonly logger: Logger;
  readonly clock: TimerSource;
  readonly limits: ApiLimits;
  /**
   * Validate handler results against the method's result schema (default false). A result that
   * fails is a defect: the client gets `Internal`. Validation also strips undeclared fields.
   *
   * Off by default because it is a full zod parse per answer on the event loop (about 180 ms
   * for a 100k-entry `status.get`, 20 ms for 10k refs) and the mappers' return types are
   * already checked against the schemas at compile time. The test rigs turn it on.
   */
  readonly validateResults?: boolean;
}

/** Options of {@link ApiServer.dispatch}. */
export interface DispatchOptions {
  /** Aborts the request (answered with `Cancelled`, or the signal's `AppError` reason). */
  readonly signal?: AbortSignal;
}

interface Connection {
  readonly id: string;
  readonly transport: ServerTransport;
  readonly watched: Set<string>;
  readonly inflight: Map<string, AbortController>;
  readonly releases: Release[];
  closed: boolean;
}

interface Registered {
  readonly group: string;
  readonly spec: MethodSpec;
}

const defaultPriority: Priority = 'interactive';

function apiError(
  code: AppError['code'],
  key: string,
  fallback: string,
  params?: Readonly<Record<string, string | number>>,
  details?: Readonly<Record<string, unknown>>,
): AppError {
  return AppError.create({
    code,
    message: params === undefined ? { key, fallback } : { key, fallback, params },
    ...(details === undefined ? {} : { details }),
  });
}

/** `a.b[0].c` style path of a zod issue (`(root)` for the top level). */
export function issuePath(path: readonly (string | number)[]): string {
  let out = '';
  for (const p of path) out += typeof p === 'number' ? `[${String(p)}]` : out === '' ? p : `.${p}`;
  return out === '' ? '(root)' : out;
}

const maxIssues = 20;

/** `InvalidArgument` listing the failing field paths of a zod error. */
export function invalidParams(method: string, error: z.ZodError): AppError {
  const issues = error.issues.slice(0, maxIssues).map((i) => ({
    path: issuePath(i.path),
    code: i.code,
    message: i.message,
  }));
  const fields = [...new Set(issues.map((i) => i.path))];
  return apiError(
    'InvalidArgument',
    'error.api.invalidParams',
    'Invalid parameters for {method}: {fields}.',
    { method, fields: fields.join(', ') },
    { method, fields, issues },
  );
}

function disposedError(): AppError {
  return apiError('Cancelled', 'error.api.disposed', 'The API server is shutting down.');
}

function mergeChanged(older: unknown, newer: unknown): unknown {
  // Both payloads passed the `repo.changed` schema before they were queued.
  const [a, b] = [older, newer] as [RepoChanged, RepoChanged];
  const areas = new Set([...a.areas, ...b.areas]);
  const generations: Record<string, number> = {};
  for (const area of changeAreas) {
    generations[area] = Math.max(a.generations[area] ?? 0, b.generations[area] ?? 0);
  }
  return {
    repoId: b.repoId,
    areas: changeAreas.filter((x) => areas.has(x)),
    generations,
    cause: b.cause,
  };
}

interface RepoChanged {
  readonly repoId: string;
  readonly areas: readonly string[];
  readonly generations: Readonly<Record<string, number>>;
  readonly cause: string;
}

function field(payload: unknown, name: string): unknown {
  return typeof payload === 'object' && payload !== null
    ? // Any non-null object can be indexed; absent fields read as undefined.
      (payload as Record<string, unknown>)[name]
    : undefined;
}

function policies(limits: ApiLimits): Record<string, EventPolicy> {
  return {
    'repo.changed': {
      kind: 'coalesce',
      windowMs: limits.changedCoalesceMs,
      key: (p) => String(field(p, 'repoId')),
      merge: mergeChanged,
    },
    'graph.progress': {
      kind: 'throttle',
      windowMs: limits.progressThrottleMs,
      key: (p) => String(field(p, 'handle')),
      flushNow: (p) => field(p, 'complete') === true,
    },
  };
}

/**
 * The API server. Groups are registered at construction (a method or event name registered
 * twice is a composition defect and throws); `attach` connects transports; `dispose` aborts
 * in-flight requests, closes transports and stops the groups.
 */
export class ApiServer {
  readonly #methods = new Map<string, Registered>();
  readonly #events = new Map<string, z.ZodTypeAny>();
  readonly #connections = new Set<Connection>();
  readonly #direct = new Set<AbortController>();
  readonly #logger: Logger;
  readonly #clock: TimerSource;
  readonly #limits: ApiLimits;
  readonly #validateResults: boolean;
  readonly #shaper: EventShaper;
  readonly #groupReleases: Release[] = [];
  readonly #shutdown = new AbortController();
  #nextConnection = 0;
  #disposed = false;

  constructor(deps: ApiServerDeps) {
    invariant(
      Number.isSafeInteger(deps.limits.maxWindowRows) &&
        deps.limits.maxWindowRows >= 1 &&
        deps.limits.maxWindowRows <= maxWindowRowsLimit,
      `maxWindowRows must be an integer in 1..${String(maxWindowRowsLimit)}`,
    );
    this.#logger = deps.logger.child({ component: 'ApiServer' });
    this.#clock = deps.clock;
    this.#limits = Object.freeze({ ...deps.limits });
    this.#validateResults = deps.validateResults ?? false;
    this.#shaper = new EventShaper(
      deps.clock,
      (event, payload, scope) => {
        this.#deliver(event, payload, scope);
      },
      policies(this.#limits),
    );
    for (const group of deps.groups) this.#register(group);
    for (const group of deps.groups) {
      if (group.start === undefined) continue;
      this.#groupReleases.push(
        group.start({
          emit: (event, payload, scope) => {
            this.emit(event, payload, scope);
          },
        }),
      );
    }
  }

  /** Registered method names, sorted (diagnostics). */
  get methodNames(): readonly string[] {
    return [...this.#methods.keys()].sort();
  }

  /** Registered event names, sorted (diagnostics). */
  get eventNames(): readonly string[] {
    return [...this.#events.keys()].sort();
  }

  /** Number of attached connections. */
  get connectionCount(): number {
    return this.#connections.size;
  }

  #register(group: MethodGroup): void {
    for (const [name, spec] of Object.entries(group.methods)) {
      const existing = this.#methods.get(name);
      invariant(
        existing === undefined,
        `method ${name} registered by both ${existing?.group ?? ''} and ${group.name}`,
      );
      this.#methods.set(name, { group: group.name, spec });
    }
    for (const [name, schema] of Object.entries(group.events ?? {})) {
      invariant(!this.#events.has(name), `event ${name} registered twice (group ${group.name})`);
      this.#events.set(name, schema);
    }
  }

  /**
   * Serves requests arriving on `transport` and sends it the events it is entitled to (all
   * unscoped events, and events of the repositories this connection opened).
   *
   * `release()` stops serving (in-flight requests are aborted) without closing the transport;
   * a transport that closes itself is released the same way.
   */
  attach(transport: ServerTransport): Release {
    if (this.#disposed) {
      transport.close();
      return { release: () => undefined };
    }
    const conn: Connection = {
      id: `c${String(++this.#nextConnection)}`,
      transport,
      watched: new Set(),
      inflight: new Map(),
      releases: [],
      closed: false,
    };
    this.#connections.add(conn);
    conn.releases.push(
      transport.onMessage((frame) => {
        this.#onFrame(conn, frame);
      }),
    );
    if (transport.onClose !== undefined) {
      conn.releases.push(
        transport.onClose(() => {
          this.#drop(conn);
        }),
      );
    }
    return {
      release: () => {
        this.#drop(conn);
      },
    };
  }

  #drop(conn: Connection): void {
    if (conn.closed) return;
    conn.closed = true;
    this.#connections.delete(conn);
    for (const r of conn.releases.splice(0)) r.release();
    for (const c of conn.inflight.values()) c.abort(AppError.cancelled());
    conn.inflight.clear();
  }

  #onFrame(conn: Connection, frame: Envelope): void {
    switch (frame.kind) {
      case 'request': {
        if (conn.inflight.has(frame.id)) {
          this.#send(conn, {
            kind: 'error',
            id: frame.id,
            error: dto.error(
              apiError('InvalidArgument', 'error.api.duplicateId', 'Request id {id} is in use.', {
                id: frame.id,
              }),
            ),
          });
          return;
        }
        void this.#dispatch(frame, undefined, conn).then((answer) => {
          this.#send(conn, answer);
        });
        return;
      }
      case 'cancel':
        // Unknown ids (already answered, never sent) are ignored.
        conn.inflight.get(frame.id)?.abort(AppError.cancelled());
        return;
      case 'response':
      case 'error':
      case 'event':
        this.#logger.debug('ignored frame from client', { kind: frame.kind, connection: conn.id });
        return;
    }
  }

  #send(conn: Connection, frame: Envelope): void {
    if (conn.closed) return;
    try {
      conn.transport.send(frame);
    } catch (e: unknown) {
      // A transport rejects frames it cannot serialise (DataCloneError) or after its port died:
      // answer the request with Internal when possible instead of leaving the client waiting.
      this.#logger.error('transport send failed', {
        connection: conn.id,
        kind: frame.kind,
        error: redact(e),
      });
      if (frame.kind === 'response') {
        try {
          conn.transport.send({ kind: 'error', id: frame.id, error: dto.error(internalError()) });
        } catch (second: unknown) {
          this.#logger.error('transport unusable', { connection: conn.id, error: redact(second) });
        }
      }
    }
  }

  /**
   * Runs one request and returns its answer (`response` or `error`; never throws). The request
   * is aborted by `o.signal`, its `meta.timeoutMs` (`Timeout`) and server disposal.
   */
  dispatch(req: Envelope, o?: DispatchOptions): Promise<Envelope> {
    return this.#dispatch(req, o?.signal, undefined);
  }

  async #dispatch(
    req: Envelope,
    outer: AbortSignal | undefined,
    conn: Connection | undefined,
  ): Promise<Envelope> {
    if (req.kind !== 'request') {
      const id = 'id' in req ? req.id : '';
      return errorEnvelope(
        id,
        apiError('InvalidArgument', 'error.api.notRequest', 'Only requests can be dispatched.'),
      );
    }
    const { id, method } = req;
    if (this.#disposed) return errorEnvelope(id, disposedError());
    const entry = this.#methods.get(method);
    if (entry === undefined) {
      return errorEnvelope(
        id,
        apiError('NotFound', 'error.api.unknownMethod', 'Unknown method {method}.', { method }),
      );
    }
    const parsed = entry.spec.params.safeParse(req.params);
    if (!parsed.success) return errorEnvelope(id, invalidParams(method, parsed.error));
    const meta: RequestMeta = req.meta ?? {};
    const controller = new AbortController();
    if (conn === undefined) this.#direct.add(controller);
    else conn.inflight.set(id, controller);
    const deadline =
      meta.timeoutMs === undefined ? undefined : timeoutSignal(this.#clock, meta.timeoutMs);
    const linked = linkSignals(outer, controller.signal, deadline?.signal, this.#shutdown.signal);
    const correlationId = meta.correlationId ?? `${conn?.id ?? 'direct'}:${id}`;
    const priority = meta.priority ?? defaultPriority;
    const logger = this.#logger.child({ correlationId, method });
    const ctx: RequestContext = {
      signal: linked.signal,
      correlationId,
      priority,
      options: { signal: linked.signal, priority, correlationId },
      logger,
      limits: this.#limits,
      emit: (event, payload, scope) => {
        this.emit(event, payload, scope);
      },
      watchRepo: (repoId) => {
        if (conn !== undefined && !conn.closed) conn.watched.add(repoId);
      },
      unwatchRepo: (repoId) => {
        conn?.watched.delete(repoId);
      },
    };
    try {
      const outcome = await this.#run(entry.spec, ctx, parsed.data, logger);
      if (!outcome.ok) return errorEnvelope(id, outcome.error);
      return this.#answer(id, method, entry.spec, outcome.value, logger);
    } finally {
      linked.release();
      deadline?.release();
      if (conn === undefined) this.#direct.delete(controller);
      else if (conn.inflight.get(id) === controller) conn.inflight.delete(id);
    }
  }

  /** Runs the handler; an abort answers at once (the handler's late result is discarded). */
  async #run(
    spec: MethodSpec,
    ctx: RequestContext,
    params: unknown,
    logger: Logger,
  ): AsyncResult<unknown> {
    const signal = ctx.signal;
    if (signal.aborted) return { ok: false, error: abortReason(signal) };
    let aborted: Release | undefined;
    const abortion = new Promise<Result<unknown>>((resolve) => {
      aborted = onAbort(signal, () => {
        resolve({ ok: false, error: abortReason(signal) });
      });
    });
    let running: AsyncResult<unknown>;
    try {
      running = spec.handler(ctx, params);
    } catch (e: unknown) {
      aborted?.release();
      return { ok: false, error: this.#defect(e, logger) };
    }
    const guarded = Promise.resolve(running).then(
      (r) =>
        isResult(r)
          ? r
          : {
              ok: false as const,
              error: this.#defect(new TypeError('handler returned a non-Result'), logger),
            },
      (e: unknown) => ({ ok: false as const, error: this.#defect(e, logger) }),
    );
    try {
      return await Promise.race([guarded, abortion]);
    } finally {
      aborted?.release();
    }
  }

  /** Converts a thrown value: an `AbortedError` keeps its error, anything else is `Internal`. */
  #defect(e: unknown, logger: Logger): AppError {
    if (e instanceof AbortedError) return e.error;
    logger.error('handler defect', { error: redact(e) });
    return internalError();
  }

  #answer(id: string, method: string, spec: MethodSpec, value: unknown, logger: Logger): Envelope {
    if (!this.#validateResults) return { kind: 'response', id, result: value };
    const checked = spec.result.safeParse(value);
    if (checked.success) return { kind: 'response', id, result: checked.data };
    logger.error('result does not match its schema', {
      method,
      issues: checked.error.issues.slice(0, maxIssues).map((i) => ({
        path: issuePath(i.path),
        message: i.message,
      })),
    });
    return errorEnvelope(id, internalError());
  }

  /**
   * Publishes an event to the attached connections: validated against its schema (unknown
   * events and invalid payloads are dropped and logged), shaped (`repo.changed` coalesced per
   * repository, `graph.progress` throttled per handle), then sent to every connection when
   * unscoped, or to the connections watching `scope.repoId`. Never throws.
   */
  emit(event: string, payload: unknown, scope?: EventScope): void {
    if (this.#disposed) return;
    const schema = this.#events.get(event);
    if (schema === undefined) {
      this.#logger.warn('unknown event dropped', { event });
      return;
    }
    const checked = schema.safeParse(payload);
    if (!checked.success) {
      this.#logger.error('invalid event payload dropped', {
        event,
        issues: checked.error.issues.slice(0, maxIssues).map((i) => issuePath(i.path)),
      });
      return;
    }
    this.#shaper.push(event, checked.data, scope);
  }

  #deliver(event: string, payload: unknown, scope: EventScope | undefined): void {
    const frame: Envelope = { kind: 'event', event, payload };
    const repoId = scope?.repoId;
    for (const conn of [...this.#connections]) {
      if (repoId !== undefined && !conn.watched.has(repoId)) continue;
      this.#send(conn, frame);
    }
  }

  /**
   * Stops everything: in-flight requests are answered `Cancelled`, pending events dropped,
   * groups stopped, transports closed. Idempotent; never throws.
   */
  async dispose(): Promise<void> {
    if (this.#disposed) return;
    this.#disposed = true;
    this.#shutdown.abort(disposedError());
    for (const c of this.#direct) c.abort(disposedError());
    this.#shaper.dispose();
    for (const conn of [...this.#connections]) {
      this.#drop(conn);
      try {
        conn.transport.close();
      } catch (e: unknown) {
        this.#logger.warn('transport close failed', { connection: conn.id, error: redact(e) });
      }
    }
    for (const r of this.#groupReleases.splice(0).reverse()) {
      try {
        r.release();
      } catch (e: unknown) {
        this.#logger.error('method group stop failed', { error: redact(e) });
      }
    }
    await Promise.resolve();
  }
}

function internalError(): AppError {
  return apiError('Internal', 'error.api.internal', 'Internal error.');
}

function errorEnvelope(id: string, error: AppError): Envelope {
  return { kind: 'error', id, error: dto.error(error) };
}

function isResult(x: unknown): x is Result<unknown> {
  if (typeof x !== 'object' || x === null) return false;
  // Reading an optional property of a non-null object.
  const ok: unknown = (x as { ok?: unknown }).ok;
  return (ok === true && 'value' in x) || (ok === false && 'error' in x && AppError.is(x.error));
}
