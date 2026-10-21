/**
 * Running one network command: per-repository serialisation (`NetworkGate`), an askpass session
 * bound to the credential flow, proxy settings, progress forwarding and the auth-failure hook.
 */
import {
  abortReason,
  deferred,
  err,
  ok,
  onAbort,
  type AsyncResult,
  type Logger,
  type Priority,
  type Release,
} from '@git-averse/kernel';

import type { CredentialRequestFlow } from '../credential-flow.js';
import type {
  AskpassSession,
  AskpassStarterPort,
  NetworkOperation,
  NetworkOptions,
  ProgressEvent,
  ProxySettings,
} from '../ports.js';

/**
 * Serialises network commands per repository (two `git fetch` runs on one repository race for
 * the same ref locks and fail). FIFO; a waiter whose signal aborts leaves the queue.
 *
 * Deadlock rule: a gate holder never waits for the repository write lock (the fetch service
 * releases the gate before recording its journal entry), while command handlers that hold the
 * write lock may wait for the gate.
 */
export class NetworkGate {
  readonly #tails = new Map<string, Promise<void>>();

  /**
   * Runs `fn` once every earlier holder of `key` is done.
   *
   * @returns `fn`'s result, or `Err(Cancelled | Timeout)` when `signal` aborts while waiting.
   */
  async run<T>(
    key: string,
    signal: AbortSignal | undefined,
    fn: () => AsyncResult<T>,
  ): AsyncResult<T> {
    const previous = this.#tails.get(key) ?? Promise.resolve();
    const mine = deferred<undefined>();
    const tail: Promise<void> = previous.then(async () => {
      await mine.promise;
    });
    this.#tails.set(key, tail);
    try {
      const waited = await waitFor(previous, signal);
      if (!waited.ok) return waited;
      return await fn();
    } finally {
      mine.resolve(undefined);
      if (this.#tails.get(key) === tail) this.#tails.delete(key);
    }
  }

  /** Whether `key` has a running or queued holder. */
  busy(key: string): boolean {
    return this.#tails.has(key);
  }
}

async function waitFor(p: Promise<void>, signal: AbortSignal | undefined): AsyncResult<void> {
  if (signal === undefined) {
    await p;
    return ok(undefined);
  }
  if (signal.aborted) return err(abortReason(signal));
  let stop: Release | undefined;
  const aborted = new Promise<'aborted'>((resolve) => {
    stop = onAbort(signal, () => {
      resolve('aborted');
    });
  });
  try {
    const first = await Promise.race([p.then(() => 'ready' as const), aborted]);
    return first === 'aborted' ? err(abortReason(signal)) : ok(undefined);
  } finally {
    stop?.release();
  }
}

/** What every network command of this module shares. */
export interface NetworkRuntime {
  readonly gate: NetworkGate;
  readonly logger: Logger;
  readonly askpass?: AskpassStarterPort | undefined;
  readonly credentials?: CredentialRequestFlow | undefined;
  /** App-level proxy and CA settings for every command (F-084). */
  readonly proxy?: (() => ProxySettings | undefined) | undefined;
  readonly stallTimeoutMs?: number | undefined;
}

/** Per-call input of {@link runNetwork}. */
export interface NetworkCall {
  /** `fetch`, `pull`, `push`, `clone`, ... (credential events, logs). */
  readonly operation: string;
  readonly repoId?: string;
  readonly signal?: AbortSignal | undefined;
  readonly priority?: Priority | undefined;
  readonly onProgress?: ((e: ProgressEvent) => void) | undefined;
}

/**
 * Runs `body` with askpass, proxy and watchdog options. Askpass is best effort: when the bridge
 * cannot start, the command runs without it (public remotes and SSH agents still work; a prompt
 * then fails as `AuthFailed`). On `AuthFailed` the answers this operation took from the
 * remembered session are forgotten, so the next attempt asks again.
 */
export async function withNetworkOptions<R>(
  rt: NetworkRuntime,
  call: NetworkCall,
  body: (o: NetworkOptions) => AsyncResult<R>,
): AsyncResult<R> {
  if (call.signal?.aborted === true) return err(abortReason(call.signal));
  const scope = rt.credentials?.scope({
    operation: call.operation,
    ...(call.repoId === undefined ? {} : { repoId: call.repoId }),
  });
  let session: AskpassSession | undefined;
  if (scope !== undefined && rt.askpass !== undefined) {
    const started = await rt.askpass.start(scope.handler);
    if (started.ok) session = started.value;
    else rt.logger.warn('askpass unavailable', { code: started.error.code, op: call.operation });
  }
  try {
    const proxy = rt.proxy?.();
    const result = await body({
      ...(call.signal === undefined ? {} : { signal: call.signal }),
      ...(call.priority === undefined ? {} : { priority: call.priority }),
      ...(session === undefined ? {} : { askpass: session }),
      ...(proxy === undefined ? {} : { proxy }),
      ...(rt.stallTimeoutMs === undefined ? {} : { stallTimeoutMs: rt.stallTimeoutMs }),
    });
    if (!result.ok && result.error.code === 'AuthFailed') scope?.authFailed();
    return result;
  } finally {
    session?.release();
    scope?.release();
  }
}

/** Starts a network operation through {@link withNetworkOptions}, forwarding its progress. */
export function runNetwork<R>(
  rt: NetworkRuntime,
  call: NetworkCall,
  start: (o: NetworkOptions) => NetworkOperation<R>,
): AsyncResult<R> {
  return withNetworkOptions(rt, call, async (o) => {
    const op = start(o);
    if (call.onProgress !== undefined) {
      const forward = call.onProgress;
      for await (const event of op) {
        try {
          forward(event);
        } catch (listenerError: unknown) {
          // A throwing progress listener is a defect of the caller; git keeps running.
          rt.logger.error('progress listener threw', { op: call.operation, error: listenerError });
        }
      }
    }
    return op.result;
  });
}
