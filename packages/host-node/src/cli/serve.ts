/**
 * `serve --message-port`: the core in a `worker_threads` worker, spoken to over a
 * `MessagePort` by an `ApiClient` (the shape an Electron main process uses with a utility
 * process). `serveOnPort` runs inside the worker; `startCoreWorker` runs in the host.
 */
import { MessageChannel, Worker } from 'node:worker_threads';

import {
  ApiClient,
  MessagePortTransport,
  type ErrorDto,
  type MessagePortLike,
} from '@git-averse/api';
import { AppError, err, ok, type AsyncResult } from '@git-averse/kernel';

import { createCore, type Core, type CoreOptions } from '../core.js';

/** The options that can cross a thread boundary (structured clone). */
export type WorkerCoreOptions = Pick<CoreOptions, 'gitPath' | 'appDataDir' | 'logLevel'>;

/** Posted by the worker on its parent port. */
export type WorkerReport =
  | { readonly type: 'ready'; readonly version: string; readonly protocol: number }
  | { readonly type: 'error'; readonly error: ErrorDto };

/** What the host passes to the worker (`workerData`). */
export interface WorkerStartData {
  readonly options: WorkerCoreOptions;
  readonly port: MessagePortLike;
}

/**
 * Creates the core and serves its API on `port` (one connection). The core is disposed when
 * the port closes.
 *
 * @returns Err from `createCore`.
 */
export async function serveOnPort(
  port: MessagePortLike,
  options: CoreOptions = {},
): AsyncResult<Core> {
  const created = await createCore(options);
  if (!created.ok) return created;
  const core = created.value;
  const transport = new MessagePortTransport(port);
  core.server.attach(transport);
  transport.onClose(() => {
    void core.dispose();
  });
  return ok(core);
}

/** A core running in a worker, and the client connected to it. */
export interface CoreWorker {
  readonly client: ApiClient;
  readonly version: string;
  readonly protocol: number;
  /** Resolves with the worker's exit code once it has ended, for whatever reason. */
  readonly exited: Promise<number>;
  /** Closes the connection, lets the worker dispose its core and waits for it to exit. */
  close(): Promise<void>;
}

/** Options of {@link startCoreWorker}. */
export interface CoreWorkerOptions {
  readonly core?: WorkerCoreOptions;
  /** Worker entry (default: `serve-worker` next to this file, `.ts` when running from source). */
  readonly workerFile?: URL;
  /** Node flags of the worker (default: the host's, which is what a TypeScript runner needs). */
  readonly execArgv?: readonly string[];
  /** Environment of the worker thread (default: the host's). */
  readonly env?: Readonly<Record<string, string>>;
  /** How long `close()` waits for the worker to exit before terminating it (default 10 s). */
  readonly exitTimeoutMs?: number;
}

function startupError(reason: string, cause?: unknown): AppError {
  return AppError.create({
    code: 'Internal',
    message: {
      key: 'error.host.workerStartup',
      fallback: 'The core worker could not start: {reason}',
      params: { reason },
    },
    ...(cause === undefined ? {} : { cause }),
  });
}

function defaultWorkerFile(): URL {
  const ext = import.meta.url.endsWith('.ts') ? 'ts' : 'js';
  return new URL(`./serve-worker.${ext}`, import.meta.url);
}

function isReport(x: unknown): x is WorkerReport {
  if (typeof x !== 'object' || x === null) return false;
  return 'type' in x && (x.type === 'ready' || x.type === 'error');
}

/**
 * Starts a worker that serves a core and connects an `ApiClient` to it.
 *
 * @returns Err with the worker's own startup error (for example `GitNotFound`), or `Internal`
 *   when the worker cannot run at all.
 */
export async function startCoreWorker(options: CoreWorkerOptions = {}): AsyncResult<CoreWorker> {
  const channel = new MessageChannel();
  const data: WorkerStartData = { options: options.core ?? {}, port: channel.port2 };
  let worker: Worker;
  try {
    worker = new Worker(options.workerFile ?? defaultWorkerFile(), {
      workerData: data,
      transferList: [channel.port2],
      ...(options.execArgv === undefined ? {} : { execArgv: [...options.execArgv] }),
      ...(options.env === undefined ? {} : { env: { ...options.env } }),
    });
  } catch (e: unknown) {
    channel.port1.close();
    return err(startupError('the worker could not be created', e));
  }
  // A persistent listener: an 'error' event with none (a crash after startup) throws in the host.
  let crash: unknown;
  worker.on('error', (e: unknown) => {
    crash = e;
  });
  const exited = new Promise<number>((resolve) => {
    worker.once('exit', (exitCode: number) => {
      resolve(exitCode);
    });
  });
  const report = await new Promise<WorkerReport | AppError>((resolve) => {
    worker.once('message', (m: unknown) => {
      resolve(isReport(m) ? m : startupError('unexpected first message'));
    });
    void exited.then(() => {
      resolve(
        crash === undefined
          ? startupError('the worker exited before it was ready')
          : startupError(crash instanceof Error ? crash.message : 'the worker failed', crash),
      );
    });
  });
  if (!(typeof report === 'object' && 'type' in report)) {
    channel.port1.close();
    await worker.terminate();
    return err(report);
  }
  if (report.type === 'error') {
    channel.port1.close();
    await exited;
    // The wire form of an AppError carries the same fields.
    return err(
      AppError.create({
        code: report.error.code,
        message: {
          key: report.error.message.key,
          fallback: report.error.message.fallback,
          ...(report.error.message.params === undefined
            ? {}
            : { params: report.error.message.params }),
        },
        retryable: report.error.retryable,
        details: report.error.details,
      }),
    );
  }
  const client = new ApiClient(new MessagePortTransport(channel.port1));
  const exitTimeoutMs = options.exitTimeoutMs ?? 10_000;
  let closing: Promise<void> | undefined;
  return ok({
    client,
    version: report.version,
    protocol: report.protocol,
    exited,
    close: () => {
      closing ??= (async () => {
        client.dispose();
        channel.port1.close();
        let timer: NodeJS.Timeout | undefined;
        const timedOut = new Promise<'timeout'>((resolve) => {
          timer = setTimeout(() => {
            resolve('timeout');
          }, exitTimeoutMs);
        });
        const outcome = await Promise.race([exited, timedOut]);
        clearTimeout(timer);
        if (outcome === 'timeout') await worker.terminate();
      })();
      return closing;
    },
  });
}
