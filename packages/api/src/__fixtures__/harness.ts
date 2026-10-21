/**
 * Unit-test harness: a server with a toy method group, connected clients and helpers.
 */
import { z } from 'zod';

import {
  AbortedError,
  AppError,
  deferred,
  err,
  ok,
  onAbort,
  type Deferred,
} from '@git-averse/kernel';
import { FakeClock, RecordingLogger } from '@git-averse/testing';

import { ApiClient, type EventTable, type MethodTable } from '../client.js';
import type { ClientTransport, ServerTransport } from '../envelope.js';
import {
  defaultApiLimits,
  defineMethod,
  type ApiLimits,
  type MethodGroup,
  type RequestContext,
} from '../method-group.js';
import { ApiServer } from '../server.js';
import { InProcessTransport } from '../transports/in-process.js';

/** Lets queued microtasks and in-process deliveries run (several hops). */
export async function flush(times = 5): Promise<void> {
  for (let i = 0; i < times; i++) await new Promise<void>((r) => setImmediate(r));
}

export const echoSchema = {
  params: z.object({ value: z.unknown() }).strict(),
  result: z.object({ value: z.unknown() }),
};

const waitSchema = {
  params: z.object({ key: z.string() }).strict(),
  result: z.object({ done: z.boolean() }),
};

const failSchema = {
  params: z
    .object({ code: z.enum(['NotFound', 'GitFailed', 'Conflict']), stderr: z.string().optional() })
    .strict(),
  result: z.null(),
};

const nested = z.object({
  a: z.object({ b: z.array(z.object({ c: z.number() })) }),
  name: z.string().min(1),
});

/** A toy group exercising every server path. */
export interface ToyGroup {
  readonly group: MethodGroup;
  /** Pending `test.wait` calls by key, with the context they got. */
  readonly waits: Map<string, { readonly gate: Deferred<undefined>; readonly ctx: RequestContext }>;
  readonly contexts: RequestContext[];
  started: number;
  stopped: number;
}

export type ToyMethods = {
  'test.echo': { params: { value: unknown }; result: { value: unknown } };
  'test.wait': { params: { key: string }; result: { done: boolean } };
  'test.fail': {
    params: { code: 'NotFound' | 'GitFailed' | 'Conflict'; stderr?: string };
    result: null;
  };
  'test.nested': { params: z.infer<typeof nested>; result: null };
  'test.throw': { params: Record<string, never>; result: null };
  'test.aborted': { params: Record<string, never>; result: null };
  'test.badResult': { params: Record<string, never>; result: null };
  'test.nonResult': { params: Record<string, never>; result: null };
  'test.emit': { params: { event: string; payload: unknown; repoId?: string }; result: null };
  'test.watch': { params: { repoId: string; on: boolean }; result: null };
  'test.ctx': {
    params: Record<string, never>;
    result: { correlationId: string; priority: string };
  };
} & MethodTable;

export type ToyEvents = {
  'test.ping': { n: number };
  'repo.changed': unknown;
  'graph.progress': unknown;
} & EventTable;

const none = z.object({}).strict();

export function toyGroup(): ToyGroup {
  const waits = new Map<string, { gate: Deferred<undefined>; ctx: RequestContext }>();
  const contexts: RequestContext[] = [];
  const state: ToyGroup = {
    waits,
    contexts,
    started: 0,
    stopped: 0,
    group: {
      name: 'toy',
      methods: {
        'test.echo': defineMethod(echoSchema, (ctx, p) => {
          contexts.push(ctx);
          return Promise.resolve(ok({ value: p.value }));
        }),
        'test.wait': defineMethod(waitSchema, async (ctx, p) => {
          const gate = deferred<undefined>();
          waits.set(p.key, { gate, ctx });
          const stop = onAbort(ctx.signal, () => {
            gate.resolve(undefined);
          });
          await gate.promise;
          stop.release();
          return ctx.signal.aborted ? err(AppError.cancelled()) : ok({ done: true });
        }),
        'test.fail': defineMethod(failSchema, (_ctx, p) =>
          Promise.resolve(
            err(
              AppError.create({
                code: p.code,
                message: {
                  key: 'test.fail',
                  fallback: 'failed with {code}',
                  params: { code: p.code },
                },
                details: p.stderr === undefined ? {} : { stderrTail: p.stderr, exitCode: 1 },
                cause: new Error('internal cause'),
              }),
            ),
          ),
        ),
        'test.nested': defineMethod({ params: nested, result: z.null() }, () =>
          Promise.resolve(ok(null)),
        ),
        'test.throw': defineMethod({ params: none, result: z.null() }, () => {
          throw new Error('boom with https://user:hunter2@example.com/x');
        }),
        'test.aborted': defineMethod({ params: none, result: z.null() }, () => {
          throw new AbortedError(AppError.timeout(5));
        }),
        'test.badResult': {
          params: none,
          result: z.object({ n: z.number() }),
          handler: () => Promise.resolve(ok({ n: 'not a number' })),
        },
        'test.nonResult': {
          params: none,
          result: z.null(),
          // A defective handler (resolves with something that is not a Result).
          handler: () => Promise.resolve(42 as never),
        },
        'test.emit': defineMethod(
          {
            params: z.object({
              event: z.string(),
              payload: z.unknown(),
              repoId: z.string().optional(),
            }),
            result: z.null(),
          },
          (ctx, p) => {
            ctx.emit(p.event, p.payload, p.repoId === undefined ? undefined : { repoId: p.repoId });
            return Promise.resolve(ok(null));
          },
        ),
        'test.watch': defineMethod(
          { params: z.object({ repoId: z.string(), on: z.boolean() }), result: z.null() },
          (ctx, p) => {
            if (p.on) ctx.watchRepo(p.repoId);
            else ctx.unwatchRepo(p.repoId);
            return Promise.resolve(ok(null));
          },
        ),
        'test.ctx': defineMethod(
          { params: none, result: z.object({ correlationId: z.string(), priority: z.string() }) },
          (ctx) =>
            Promise.resolve(ok({ correlationId: ctx.correlationId, priority: ctx.priority })),
        ),
      },
      events: {
        'test.ping': z.object({ n: z.number() }),
        'repo.changed': z.object({
          repoId: z.string(),
          areas: z.array(z.string()),
          generations: z.record(z.number()),
          cause: z.string(),
        }),
        'graph.progress': z.object({
          repoId: z.string(),
          handle: z.string(),
          loaded: z.number(),
          complete: z.boolean(),
        }),
      },
      start: () => {
        state.started++;
        return {
          release: () => {
            state.stopped++;
          },
        };
      },
    },
  };
  return state;
}

export interface Rig {
  readonly server: ApiServer;
  readonly clock: FakeClock;
  readonly logger: RecordingLogger;
  readonly toy: ToyGroup;
  connect(opts?: { clone?: boolean }): {
    client: ApiClient<ToyMethods, ToyEvents>;
    clientEnd: ClientTransport;
    serverEnd: ServerTransport;
  };
}

/** A server with the toy group and in-process connections. */
export function rig(limits: Partial<ApiLimits> = {}, extra: readonly MethodGroup[] = []): Rig {
  const clock = new FakeClock();
  const logger = new RecordingLogger();
  const toy = toyGroup();
  const server = new ApiServer({
    groups: [toy.group, ...extra],
    logger,
    clock,
    limits: { ...defaultApiLimits, ...limits },
    validateResults: true,
  });
  return {
    server,
    clock,
    logger,
    toy,
    connect: (opts = {}) => {
      const [clientEnd, serverEnd] = InProcessTransport.pair(opts);
      server.attach(serverEnd);
      return { client: new ApiClient<ToyMethods, ToyEvents>(clientEnd), clientEnd, serverEnd };
    },
  };
}
