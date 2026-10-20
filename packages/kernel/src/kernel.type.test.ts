import { describe, expectTypeOf, it } from 'vitest';

import {
  AppError,
  ByteBoundedLru,
  ByteBudget,
  EventBus,
  Lru,
  Result,
  SingleValueCache,
  createLogger,
  createResultStream,
  deferred,
  err,
  linkSignals,
  noopMetrics,
  ok,
  redact,
  secret,
  singleFlight,
  timeoutSignal,
  yieldEvery,
  type AsyncResult,
  type Brand,
  type ByteBudgetSlice,
  type CallOptions,
  type Err,
  type ErrorCode,
  type GenerationVector,
  type Logger,
  type Message,
  type Ok,
  type Priority,
  type Release,
  type ResultStream,
  type Secret,
  type StreamSummary,
  type TimerSource,
} from './index.js';

describe('public surface types', () => {
  it('Result narrows on .ok', () => {
    const r = ok(1) as Result<number, string>;
    if (r.ok) expectTypeOf(r).toEqualTypeOf<Ok<number>>();
    else expectTypeOf(r).toEqualTypeOf<Err<string>>();
    expectTypeOf<Result<number>>().toEqualTypeOf<Ok<number> | Err<AppError>>();
    expectTypeOf<AsyncResult<string>>().toEqualTypeOf<Promise<Result<string>>>();
    expectTypeOf(err('x')).toEqualTypeOf<Err<string>>();
  });

  it('Result combinators infer types', () => {
    const r = ok(2) as Result<number, 'e1'>;
    expectTypeOf(Result.map(r, (n) => String(n))).toEqualTypeOf<Result<string, 'e1'>>();
    expectTypeOf(Result.mapErr(r, () => 42 as const)).toEqualTypeOf<Result<number, 42>>();
    expectTypeOf(Result.andThen(r, (n) => (n > 0 ? ok(n) : err('e2' as const)))).toEqualTypeOf<
      Result<number, 'e1' | 'e2'>
    >();
    expectTypeOf(Result.unwrapOr(r, null)).toEqualTypeOf<number | null>();
    const all = Result.all([ok(1), ok('a'), err(true)]);
    expectTypeOf(all).toEqualTypeOf<Result<[number, string, never], boolean>>();
    expectTypeOf(Result.fromThrowable(() => 1)).toEqualTypeOf<Result<number>>();
    expectTypeOf(Result.fromPromise(Promise.resolve('s'))).toEqualTypeOf<AsyncResult<string>>();
    if (Result.isErr(r)) expectTypeOf(r.error).toEqualTypeOf<'e1'>();
  });

  it('AppError and codes', () => {
    expectTypeOf<AppError['code']>().toEqualTypeOf<ErrorCode>();
    expectTypeOf<'Cancelled'>().toExtend<ErrorCode>();
    expectTypeOf<'NotACode'>().not.toExtend<ErrorCode>();
    expectTypeOf(AppError.create).parameter(0).toHaveProperty('message').toEqualTypeOf<Message>();
    expectTypeOf(AppError.is).guards.toEqualTypeOf<AppError>();
    expectTypeOf(AppError.timeout).parameters.toEqualTypeOf<[number]>();
  });

  it('Secret is a branded string, not assignable from string', () => {
    expectTypeOf(secret('x')).toEqualTypeOf<Secret>();
    expectTypeOf<Secret>().toExtend<string>();
    expectTypeOf<string>().not.toExtend<Secret>();
    expectTypeOf<Brand<string, 'Oid'>>().not.toExtend<Secret>();
    expectTypeOf(redact).returns.toBeUnknown();
  });

  it('call options and helpers', () => {
    expectTypeOf<Priority>().toEqualTypeOf<
      'interactive' | 'visible' | 'background' | 'maintenance'
    >();
    expectTypeOf<CallOptions['signal']>().toEqualTypeOf<AbortSignal | undefined>();
    expectTypeOf(linkSignals()).toEqualTypeOf<{ readonly signal: AbortSignal } & Release>();
    expectTypeOf(timeoutSignal).parameter(0).toEqualTypeOf<TimerSource>();
    expectTypeOf(deferred<number>().promise).toEqualTypeOf<Promise<number>>();
    expectTypeOf(yieldEvery).returns.toEqualTypeOf<{ tick(): Promise<void> | undefined }>();
  });

  it('streams', () => {
    const s = createResultStream<number>(() => Promise.resolve(ok({ count: 0, partial: false })));
    expectTypeOf(s).toEqualTypeOf<ResultStream<number>>();
    expectTypeOf(s.completion).toEqualTypeOf<Promise<Result<StreamSummary>>>();
    expectTypeOf(s).toExtend<AsyncIterable<number>>();
  });

  it('EventBus is keyed by the event map', () => {
    const bus = new EventBus<{ 'repo.changed': { areas: readonly string[] }; tick: number }>();
    bus.on('tick', (n) => {
      expectTypeOf(n).toEqualTypeOf<number>();
    });
    // @ts-expect-error -- unknown event name
    bus.emit('nope', 1);
    // @ts-expect-error -- wrong payload type
    bus.emit('tick', 'one');
    expectTypeOf(bus.on('tick', () => undefined)).toEqualTypeOf<Release>();
  });

  it('caches', () => {
    expectTypeOf(new Lru<string, number>(1).get('a')).toEqualTypeOf<number | undefined>();
    const slice = new ByteBudget(1).reserve('s', 1);
    expectTypeOf(slice).toEqualTypeOf<ByteBudgetSlice>();
    expectTypeOf(
      new ByteBoundedLru<string, Uint8Array>(slice, (b) => b.length).set,
    ).returns.toEqualTypeOf<boolean>();
    type Generations = Readonly<Record<'refs' | 'head', number>>;
    expectTypeOf<Generations>().toExtend<GenerationVector>();
    const cache = new SingleValueCache<string, Generations>();
    expectTypeOf(cache.get()).toEqualTypeOf<
      { readonly value: string; readonly generations: Generations } | undefined
    >();
  });

  it('singleFlight keeps the argument and result types', () => {
    const f = singleFlight(
      (repo: { id: string }): AsyncResult<number> => Promise.resolve(ok(repo.id.length)),
      (repo) => repo.id,
    );
    expectTypeOf(f).toEqualTypeOf<(arg: { id: string }, o?: CallOptions) => AsyncResult<number>>();
  });

  it('logger and metrics', () => {
    expectTypeOf(createLogger([], 'info')).toEqualTypeOf<Logger>();
    expectTypeOf(noopMetrics.counter('x').inc).parameters.toEqualTypeOf<[n?: number]>();
  });
});
