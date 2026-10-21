/**
 * Method groups (Registry pattern): the unit in which methods and events are registered on the
 * `ApiServer`. Later waves add groups (`api-local`, `api-remote`, ...) without touching the
 * server.
 */
import type { z } from 'zod';

import type { AsyncResult, CallOptions, Logger, Priority, Release } from '@git-averse/kernel';

/** Server limits (architecture.md §9.4: rows window, event throttling and coalescing). */
export interface ApiLimits {
  /** Largest `graph.rows` window (at most 1000, the schema's bound). */
  readonly maxWindowRows: number;
  /** Minimum spacing of `graph.progress` events per handle. */
  readonly progressThrottleMs: number;
  /** Window in which `repo.changed` events of one repository are merged. */
  readonly changedCoalesceMs: number;
}

/** The limits of the plan (1000 rows, 100 ms, 50 ms). */
export const defaultApiLimits: ApiLimits = Object.freeze({
  maxWindowRows: 1000,
  progressThrottleMs: 100,
  changedCoalesceMs: 50,
});

/** Who receives an event: everyone (no scope) or connections watching `repoId`. */
export interface EventScope {
  readonly repoId?: string;
}

/** Where groups publish events (the server). */
export interface EventSink {
  /** Validates, shapes (coalesce/throttle) and fans out an event; never throws. */
  emit(event: string, payload: unknown, scope?: EventScope): void;
}

/** What a handler gets besides its parameters. */
export interface RequestContext {
  /** Aborts on cancel envelope, client disconnect, deadline (`Timeout`) or server dispose. */
  readonly signal: AbortSignal;
  readonly correlationId: string;
  readonly priority: Priority;
  /** `{ signal, priority, correlationId }`, ready to hand to services (additive). */
  readonly options: CallOptions;
  /** Logger bound to the correlation id and method (additive). */
  readonly logger: Logger;
  /** The server's limits (additive). */
  readonly limits: ApiLimits;
  /** Publishes an event through the server (same as `ApiServer.emit`). */
  emit(event: string, payload: unknown, scope?: EventScope): void;
  /**
   * Subscribes the calling connection to events scoped to `repoId` (additive; `repos.open`
   * uses it). No-op for requests dispatched without a connection.
   */
  watchRepo(repoId: string): void;
  /** Reverses {@link watchRepo} (additive). */
  unwatchRepo(repoId: string): void;
}

/** One method: schemas plus handler. The server validates `params` before calling `handler`. */
export interface MethodSpec {
  readonly params: z.ZodTypeAny;
  readonly result: z.ZodTypeAny;
  readonly handler: (ctx: RequestContext, params: unknown) => AsyncResult<unknown>;
}

/** A named set of methods and events. */
export interface MethodGroup {
  readonly name: string;
  readonly methods: Readonly<Record<string, MethodSpec>>;
  readonly events?: Readonly<Record<string, z.ZodTypeAny>>;
  /**
   * Called once by the server that registers the group, to bridge service events into `sink`
   * (additive). The returned handle is released when the server is disposed; it also
   * disposes whatever the group created itself.
   */
  start?(sink: EventSink): Release;
}

/** A method group whose method names are known statically (for type tests and composition). */
export type TypedMethodGroup<K extends string> = MethodGroup & {
  readonly methods: Readonly<Record<K, MethodSpec>>;
};

/**
 * Binds a handler to its schemas with typed parameters and result.
 *
 * The server parses `params` with `schema.params` before calling the handler, so the handler
 * sees `z.infer` of it; the result type is checked against `schema.result` at compile time
 * (and at run time when the server validates results).
 */
export function defineMethod<P extends z.ZodTypeAny, R extends z.ZodTypeAny>(
  schema: { readonly params: P; readonly result: R },
  handler: (ctx: RequestContext, params: z.infer<P>) => AsyncResult<z.input<R>>,
): MethodSpec {
  return {
    params: schema.params,
    result: schema.result,
    // The server only calls handlers with the output of `schema.params.safeParse`.
    handler: (ctx, params) => handler(ctx, params),
  };
}
