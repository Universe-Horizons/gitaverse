/**
 * @git-averse/adapter-node — Node.js implementations of the OS ports (module M-10).
 *
 * Deviations from and additions to the plan's interface sketch (implementation-plan.md, M-10),
 * kept minimal:
 *
 * 1. Constructors take the sketched arguments plus optional, documented extras. Test seams
 *    (`platform`, `ops`, `delay`, `probe`, `parcel`, `fsWatch`, `timers`) let unit tests inject
 *    failures and platform rules without touching the real OS; production code never sets them.
 *    Tuning extras: `NodeProcessSpawner({ killGraceMs })`, `NodeFileWatcher({ coalesceMs,
 *    maxBatchPaths, maxWatchedDirs })`, `ConsoleLoggerSink({ stream, level })`.
 * 2. `NodeEnv(appName, shim?)`: the optional `ProcessShim` resolves paths for any platform in
 *    unit tests ("FakeEnv-like process shim" in the plan).
 * 3. `NodeFileSystem.appendFile` (fsynced append) is an extra public method, not part of
 *    `FileSystemPort`; `JsonFileDocumentStore` uses it for durable JSONL appends and falls back
 *    to an atomic rewrite for other `FileSystemPort` implementations.
 * 4. `NodeHttpClient.dispose()` and `PinoLoggerSink.dispose()` release connections / the log
 *    file; `RingBufferSink.clear()` empties the buffer.
 * 5. `NodeFileWatcher` degrades to `backend: 'none'` on watch-resource exhaustion and returns
 *    `Io` with `details.reason: 'watchLimit'` (the port documents `Io` for inotify limits).
 *    `NodeHttpClient` follows redirects itself so `HttpResponse.url` is the final URL.
 * 6. Exported option interfaces (`NodeFileSystemOptions`, `RetryPolicy`, ...) and
 *    `NodeChildProcessHandle` / `PipeIterable` (the concrete handle and stream types) are
 *    exported as types so callers can name them.
 */
export { SystemClock } from './clock/system-clock.js';
export { NodeEnv, type ProcessShim } from './env/node-env.js';
export {
  NodeFileSystem,
  type FsOps,
  type NodeFileSystemOptions,
  type RetryPolicy,
} from './fs/node-file-system.js';
export {
  NodeProcessSpawner,
  type NodeChildProcessHandle,
  type NodeProcessSpawnerOptions,
} from './process/node-process-spawner.js';
export type { PipeIterable } from './process/pipe-iterable.js';
export type { ExecutableProbe } from './process/resolve-executable.js';
export {
  NodeFileWatcher,
  type NodeFileWatcherOptions,
  type ParcelEventLike,
  type ParcelLike,
} from './watch/node-file-watcher.js';
export type { FsWatchFn, FsWatcherLike } from './watch/fs-watch.js';
export { JsonFileDocumentStore } from './store/json-file-document-store.js';
export { NodeHttpClient, type NodeHttpClientOptions } from './http/node-http-client.js';
export {
  ConsoleLoggerSink,
  PinoLoggerSink,
  RingBufferSink,
  type ConsoleLoggerSinkOptions,
  type PinoLoggerSinkOptions,
  type TextStream,
} from './log/sinks.js';
