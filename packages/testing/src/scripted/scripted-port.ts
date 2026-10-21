/** Recording stubs for write ports: expected calls return scripted values, others are flagged. */
import { abortReason, err, onAbort, type TimerSource } from '@git-averse/kernel';

import { fakeError } from '../internal/errors.js';
import { sleep } from '../internal/flush.js';

import { deepEqual, describeValue } from './deep-equal.js';

type AnyFn = (...args: never[]) => unknown;

/** Keys of `T` whose values are functions. */
export type MethodKeys<T> = {
  [K in keyof T]-?: T[K] extends AnyFn ? K : never;
}[keyof T] &
  string;

type MethodOf<T, K extends MethodKeys<T>> = Extract<T[K], AnyFn>;

/** Arguments of method `K` of `T`. */
export type MethodArgs<T, K extends MethodKeys<T>> = Parameters<MethodOf<T, K>>;

/** Resolved return value of method `K` of `T`. */
export type MethodResult<T, K extends MethodKeys<T>> = Awaited<ReturnType<MethodOf<T, K>>>;

/**
 * Selects calls: a predicate over the arguments, or the expected leading arguments compared
 * deeply (arguments beyond the list are not checked).
 */
export type ArgsMatcher<A extends readonly unknown[]> =
  ((...args: A) => boolean) | Readonly<Partial<A>>;

/** Fluent configuration of one expected call. */
export interface Expectation<R> {
  /** The call resolves with `v`. */
  returns(v: R): Expectation<R>;
  /** The call waits `ms` (on the port's clock) first; an aborted `signal` ends it with `Err`. */
  delays(ms: number): Expectation<R>;
  /** The call rejects with `e` (a defect: ports report expected failures as `Err`). */
  throws(e: unknown): Expectation<R>;
  /** Serves exactly `n` calls (default 1). */
  times(n: number): Expectation<R>;
  /** Serves any number of calls. */
  persist(): Expectation<R>;
}

/** One recorded call. */
export interface ScriptedCall {
  readonly method: string;
  readonly args: readonly unknown[];
  /** False when no expectation matched (the call resolved with `Err(Internal)`). */
  readonly expected: boolean;
}

/** Control surface added to a scripted port. */
export interface ScriptedControls<T> {
  /** Declares an expected call of `method` (optionally only with matching arguments). */
  expectCall<K extends MethodKeys<T>>(
    method: K,
    matcher?: ArgsMatcher<MethodArgs<T, K>>,
  ): Expectation<MethodResult<T, K>>;
  /** Every call in order. */
  readonly calls: readonly ScriptedCall[];
  /** Argument lists of the calls of `method`. */
  callsTo<K extends MethodKeys<T>>(method: K): readonly MethodArgs<T, K>[];
  /** Throws when a call matched no expectation. */
  verifyNoUnexpectedCalls(): void;
  /** Throws when an expectation was not used as often as declared. */
  verifyAllExpectationsMet(): void;
}

/** A port `T` whose methods are scripted, plus {@link ScriptedControls}. */
export type ScriptedPort<T extends object> = T & ScriptedControls<T>;

/** Options of {@link scriptedPort}. */
export interface ScriptedPortOptions {
  /** Timer source of `delays()`; real time when absent. */
  readonly clock?: TimerSource;
}

type Outcome =
  | { readonly kind: 'value'; readonly value: unknown }
  | { readonly kind: 'throw'; readonly error: unknown };

class ExpectationImpl implements Expectation<unknown> {
  readonly method: string;
  readonly matcher: ArgsMatcher<readonly unknown[]> | undefined;
  outcome: Outcome = { kind: 'value', value: undefined };
  delayMs = 0;
  limit: number | undefined = 1;
  used = 0;

  constructor(method: string, matcher: ArgsMatcher<readonly unknown[]> | undefined) {
    this.method = method;
    this.matcher = matcher;
  }

  get available(): boolean {
    return this.limit === undefined || this.used < this.limit;
  }

  accepts(args: readonly unknown[]): boolean {
    const m = this.matcher;
    if (m === undefined) return true;
    if (typeof m === 'function') return m(...args);
    return m.every((expected, i) => deepEqual(expected, args[i]));
  }

  returns(v: unknown): this {
    this.outcome = { kind: 'value', value: v };
    return this;
  }

  delays(ms: number): this {
    this.delayMs = Math.max(0, ms);
    return this;
  }

  throws(e: unknown): this {
    this.outcome = { kind: 'throw', error: e };
    return this;
  }

  times(n: number): this {
    if (!Number.isInteger(n) || n < 1) throw new RangeError('times(n) needs a positive integer');
    this.limit = n;
    return this;
  }

  persist(): this {
    this.limit = undefined;
    return this;
  }
}

function signalOf(args: readonly unknown[]): AbortSignal | undefined {
  const last: unknown = args[args.length - 1];
  if (typeof last !== 'object' || last === null || !('signal' in last)) return undefined;
  const s: unknown = last.signal;
  return s instanceof AbortSignal ? s : undefined;
}

/**
 * Names that promise resolution, `JSON.stringify` and assertion libraries probe on arbitrary
 * objects. No port method is called this, so they resolve to `undefined` instead of becoming
 * recording methods (which would log phantom unexpected calls).
 */
const probedNames = new Set(['then', 'catch', 'finally', 'toJSON', 'asymmetricMatch', '$$typeof']);

/**
 * Creates a stub of port `T` named `name` (used in failure messages). Every method returns a
 * promise: an expected call resolves with its scripted value (default `undefined`), an
 * unexpected one resolves with `Err(Internal)` and is reported by `verifyNoUnexpectedCalls`.
 * Expectations are consumed in declaration order; the first unused match serves a call.
 *
 * The stub is not thenable (`then` is undefined), so it can be returned from async functions.
 */
export function scriptedPort<T extends object>(
  name: string,
  opts: ScriptedPortOptions = {},
): ScriptedPort<T> {
  const expectations: ExpectationImpl[] = [];
  const calls: ScriptedCall[] = [];
  const methods = new Map<string, (...args: unknown[]) => Promise<unknown>>();

  const invoke = async (method: string, args: unknown[]): Promise<unknown> => {
    const e = expectations.find((x) => x.method === method && x.available && x.accepts(args));
    calls.push({ method, args, expected: e !== undefined });
    if (e === undefined) {
      return err(
        fakeError('Internal', 'scripted.unexpected', `Unexpected call of ${name}.${method}.`, {
          port: name,
          method,
        }),
      );
    }
    e.used++;
    if (e.delayMs > 0) {
      const signal = signalOf(args);
      const wait = sleep(opts.clock, e.delayMs);
      let abortHandle: { release(): void } | undefined;
      const aborted = new Promise<'aborted'>((resolve) => {
        if (signal !== undefined)
          abortHandle = onAbort(signal, () => {
            resolve('aborted');
          });
      });
      const winner = await Promise.race([wait.done.then(() => 'done' as const), aborted]);
      wait.release();
      abortHandle?.release();
      if (winner === 'aborted' && signal !== undefined) return err(abortReason(signal));
    }
    if (e.outcome.kind === 'throw') throw e.outcome.error;
    return e.outcome.value;
  };

  const controls: ScriptedControls<T> = {
    expectCall: (method, matcher) => {
      // The typed matcher accepts the method's own parameter list; it is stored untyped.
      const x = new ExpectationImpl(method, matcher as ArgsMatcher<readonly unknown[]> | undefined);
      expectations.push(x);
      // Expectation<unknown> serves every Expectation<R>: values are only stored and returned.
      return x;
    },
    get calls() {
      return calls;
    },
    callsTo: (method) =>
      // Calls of `method` were made through T[method], so their arguments have its types.
      calls.filter((c) => c.method === method).map((c) => c.args) as never,
    verifyNoUnexpectedCalls: () => {
      const bad = calls.filter((c) => !c.expected);
      if (bad.length > 0) {
        const lines = bad.map(
          (c) => `${name}.${c.method}(${c.args.map(describeValue).join(', ')})`,
        );
        throw new Error(`${name}: unexpected call(s):\n  ${lines.join('\n  ')}`);
      }
    },
    verifyAllExpectationsMet: () => {
      const unmet = expectations.filter((x) => x.used < (x.limit ?? 1));
      if (unmet.length > 0) {
        const lines = unmet.map(
          (x) =>
            `${name}.${x.method}: used ${x.used} of ${x.limit === undefined ? 'at least 1' : String(x.limit)}`,
        );
        throw new Error(`${name}: expected call(s) not made:\n  ${lines.join('\n  ')}`);
      }
    },
  };

  const proxy = new Proxy(controls, {
    get(target, prop, receiver) {
      if (typeof prop === 'symbol' || probedNames.has(prop)) return undefined;
      // The controls, and Object.prototype members such as `toString` and `constructor`.
      if (prop in target) {
        const own: unknown = Reflect.get(target, prop, receiver);
        return own;
      }
      let fn = methods.get(prop);
      if (fn === undefined) {
        fn = (...args: unknown[]) => invoke(prop, args);
        methods.set(prop, fn);
      }
      return fn;
    },
  });
  // Every string key other than the controls resolves to a recording method, which is T's shape.
  return proxy as ScriptedPort<T>;
}
