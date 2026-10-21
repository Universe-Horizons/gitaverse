/**
 * `ApiClient`: typed calls and event subscriptions over a transport.
 */
import {
  AppError,
  EventBus,
  abortReason,
  err,
  linkSignals,
  ok,
  onAbort,
  timeoutSignal,
  type Priority,
  type Release,
  type Result,
  type TimerSource,
} from '@git-averse/kernel';

import { dto } from './dto.js';
import type { ClientTransport, Envelope, RequestMeta } from './envelope.js';
import type { ErrorDto } from './schemas/common.js';
import type { ApiEvents, ApiMethods } from './schemas/methods.js';

/** A method table: `params` and `result` per method name. */
export type MethodTable = Readonly<
  Record<string, { readonly params: unknown; readonly result: unknown }>
>;
/** An event table: payload per event name. */
export type EventTable = Readonly<Record<string, unknown>>;

/** Options of {@link ApiClient.call}. */
export interface ApiCallOptions {
  /** Aborting sends a `cancel` envelope and answers `Cancelled` (or the reason's `AppError`). */
  readonly signal?: AbortSignal;
  /**
   * Deadline in milliseconds. The server enforces it with its clock and answers `Timeout`; a
   * client built with a `clock` enforces it too, so a call never hangs on a dead peer.
   */
  readonly timeoutMs?: number;
  readonly priority?: Priority;
  readonly correlationId?: string;
  /** Request id to use (so the caller can `cancel(id)` later); must be unique while pending. */
  readonly requestId?: string;
}

/** Options of the {@link ApiClient} constructor. */
export interface ApiClientOptions {
  /** Prefix of generated request ids (default `r`). */
  readonly idPrefix?: string;
  /**
   * Enables client-side enforcement of `timeoutMs` (the call answers `Timeout` and cancels the
   * request even when the server never answers). Without a clock only the server's deadline
   * applies (additive).
   */
  readonly clock?: TimerSource;
}

interface PendingCall {
  readonly resolve: (r: Result<unknown, ErrorDto>) => void;
  readonly abort: Release;
}

function clientError(code: AppError['code'], key: string, fallback: string): ErrorDto {
  return dto.error(AppError.create({ code, message: { key, fallback } }));
}

function connectionClosed(): ErrorDto {
  return clientError('Io', 'error.api.connectionClosed', 'The connection to the core closed.');
}

/**
 * Typed client of an `ApiServer`. Never throws for expected failures: every call resolves to a
 * `Result` whose error is the server's (redacted) `ErrorDto`.
 *
 * `M` and `E` default to the Round 1 tables; packages adding method groups instantiate the
 * client with their extended tables (additive generic parameters).
 */
export class ApiClient<M extends MethodTable = ApiMethods, E extends EventTable = ApiEvents> {
  readonly #transport: ClientTransport;
  readonly #pending = new Map<string, PendingCall>();
  readonly #events = new EventBus<Record<string, unknown>>();
  readonly #releases: Release[] = [];
  readonly #idPrefix: string;
  readonly #clock: TimerSource | undefined;
  #next = 0;
  #disposed = false;
  /** The transport reported its closure (calls fail fast with `Io`). */
  #closed = false;

  constructor(transport: ClientTransport, opts: ApiClientOptions = {}) {
    this.#transport = transport;
    this.#idPrefix = opts.idPrefix ?? 'r';
    this.#clock = opts.clock;
    this.#releases.push(
      transport.onMessage((frame) => {
        this.#onFrame(frame);
      }),
    );
    if (transport.onClose !== undefined) {
      this.#releases.push(
        transport.onClose(() => {
          this.#closed = true;
          this.#failAll(connectionClosed());
        }),
      );
    }
  }

  /** Number of calls awaiting an answer. */
  get pendingCount(): number {
    return this.#pending.size;
  }

  /**
   * Calls `method`. Resolves with the result, or with the server's error (`InvalidArgument`
   * with field paths, `NotFound` for an unknown method, the handler's error, ...). Aborting
   * `o.signal` or {@link cancel} answers `Cancelled` at once and tells the server.
   */
  call<K extends keyof M & string>(
    method: K,
    params: M[K]['params'],
    o: ApiCallOptions = {},
  ): Promise<Result<M[K]['result'], ErrorDto>> {
    if (this.#disposed) {
      return Promise.resolve(
        err(clientError('Cancelled', 'error.api.clientDisposed', 'The API client is disposed.')),
      );
    }
    if (this.#closed) return Promise.resolve(err(connectionClosed()));
    const deadline =
      this.#clock !== undefined && o.timeoutMs !== undefined
        ? timeoutSignal(this.#clock, o.timeoutMs)
        : undefined;
    const linked = deadline === undefined ? undefined : linkSignals(o.signal, deadline.signal);
    const signal = linked?.signal ?? o.signal;
    const releaseSignals = (): void => {
      linked?.release();
      deadline?.release();
    };
    if (signal?.aborted === true) {
      releaseSignals();
      return Promise.resolve(err(dto.error(abortReason(signal))));
    }
    const id = o.requestId ?? `${this.#idPrefix}${String(++this.#next)}`;
    if (this.#pending.has(id)) {
      releaseSignals();
      return Promise.resolve(
        err(
          dto.error(
            AppError.create({
              code: 'InvalidArgument',
              message: {
                key: 'error.api.duplicateId',
                fallback: 'Request id {id} is in use.',
                params: { id },
              },
            }),
          ),
        ),
      );
    }
    const meta: { -readonly [K in keyof RequestMeta]: RequestMeta[K] } = {};
    if (o.correlationId !== undefined) meta.correlationId = o.correlationId;
    if (o.priority !== undefined) meta.priority = o.priority;
    if (o.timeoutMs !== undefined) meta.timeoutMs = o.timeoutMs;
    return new Promise<Result<M[K]['result'], ErrorDto>>((resolve) => {
      const aborted =
        signal === undefined
          ? undefined
          : onAbort(signal, () => {
              this.#settle(id, err(dto.error(abortReason(signal))), true);
            });
      const abort: Release = {
        release: () => {
          aborted?.release();
          releaseSignals();
        },
      };
      // Results are produced by the server from the method's result schema.
      this.#pending.set(id, { resolve: resolve, abort });
      const frame: Envelope = {
        kind: 'request',
        id,
        method,
        params,
        ...(Object.keys(meta).length === 0 ? {} : { meta }),
      };
      try {
        this.#transport.send(frame);
      } catch (e: unknown) {
        // The transport refused the frame (closed port, unclonable parameters).
        this.#settle(
          id,
          err(
            dto.error(
              AppError.create({
                code: 'InvalidArgument',
                message: {
                  key: 'error.api.sendFailed',
                  fallback: 'The request could not be sent.',
                },
                cause: e,
              }),
            ),
          ),
          false,
        );
      }
    });
  }

  /** Subscribes to an event; `release()` unsubscribes. */
  on<K extends keyof E & string>(event: K, fn: (payload: E[K]) => void): Release {
    // Payloads under key K are produced from the event's schema by the server.
    return this.#events.on(event, fn as (payload: unknown) => void);
  }

  /** Cancels a pending call: answers it `Cancelled` and tells the server. Unknown ids are ignored. */
  cancel(requestId: string): void {
    this.#settle(requestId, err(dto.error(AppError.cancelled())), true);
  }

  /** Answers every pending call `Cancelled`, drops listeners and closes the transport. Idempotent. */
  dispose(): void {
    if (this.#disposed) return;
    this.#disposed = true;
    this.#failAll(
      clientError('Cancelled', 'error.api.clientDisposed', 'The API client is disposed.'),
    );
    for (const r of this.#releases.splice(0)) r.release();
    this.#events.clear();
    this.#transport.close();
  }

  #failAll(error: ErrorDto): void {
    for (const id of [...this.#pending.keys()]) this.#settle(id, err(error), false);
  }

  #settle(id: string, result: Result<unknown, ErrorDto>, notifyServer: boolean): void {
    const call = this.#pending.get(id);
    if (call === undefined) return;
    this.#pending.delete(id);
    call.abort.release();
    if (notifyServer) {
      try {
        this.#transport.send({ kind: 'cancel', id });
      } catch {
        // The connection is gone; the server aborts in-flight requests of dead connections.
      }
    }
    call.resolve(result);
  }

  #onFrame(frame: Envelope): void {
    switch (frame.kind) {
      case 'response':
        this.#settle(frame.id, ok(frame.result), false);
        return;
      case 'error':
        this.#settle(frame.id, err(frame.error), false);
        return;
      case 'event':
        this.#events.emit(frame.event, frame.payload);
        return;
      case 'request':
      case 'cancel':
        // Servers do not call clients.
        return;
    }
  }
}
