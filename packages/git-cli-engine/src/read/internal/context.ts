/**
 * Shared plumbing of the CLI read engine: the dependencies every port adapter uses, command
 * construction, buffered and streamed execution, and the engine's own error constructors.
 */
import type { RepositoryInfo } from '@git-averse/domain';
import {
  type CatFileBatchPool,
  GitCommandBuilder,
  type GitCommand,
  type GitInstallation,
  type GitOutput,
  type GitRunner,
} from '@git-averse/git-cli-exec';
import {
  AppError,
  abortReason,
  createResultStream,
  err,
  ok,
  onAbort,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Result,
  type ResultStream,
  type StreamSummary,
} from '@git-averse/kernel';
import type { ClockPort, FileSystemPort, GitCapabilities } from '@git-averse/ports';

/** Everything a port adapter of the read engine needs. */
export interface ReadContext {
  readonly installation: GitInstallation;
  /** Installation capabilities with `capabilitiesOverride` applied. */
  readonly caps: GitCapabilities;
  readonly executor: GitRunner;
  readonly fs: FileSystemPort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  /** The object pool of `repo` (one per repository id, owned by the engine). */
  pool(repo: RepositoryInfo): CatFileBatchPool;
}

/** A read-only command for `repo` (`null`: outside any repository). */
export function readCommand(ctx: ReadContext, repo: RepositoryInfo | null): GitCommandBuilder {
  return GitCommandBuilder.for(repo, ctx.installation).readOnly();
}

/** A command that may write (`init`, `config set/unset`); cancellation is `queued-only`. */
export function writeCommand(ctx: ReadContext, repo: RepositoryInfo | null): GitCommandBuilder {
  return GitCommandBuilder.for(repo, ctx.installation);
}

/** Err with the abort reason (`Cancelled` or `Timeout`) when `o.signal` already aborted. */
export function abortedResult(o: CallOptions | undefined): Result<never> | undefined {
  const signal = o?.signal;
  return signal?.aborted === true ? err(abortReason(signal)) : undefined;
}

/**
 * Builds and runs `b`, buffering stdout.
 *
 * @returns the executor's result; Err with `InvalidArgument` when the builder refused a value.
 */
export async function runGit(
  ctx: ReadContext,
  b: GitCommandBuilder,
  o?: CallOptions,
  maxStdoutBytes?: number,
): AsyncResult<GitOutput> {
  const aborted = abortedResult(o);
  if (aborted !== undefined) return aborted;
  const cmd = b.tryBuild();
  if (!cmd.ok) return cmd;
  return ctx.executor.run(cmd.value, {
    ...o,
    ...(maxStdoutBytes === undefined ? {} : { maxStdoutBytes }),
  });
}

const decoder = new TextDecoder('utf-8', { fatal: false });

/** Lossy UTF-8 decoding of git output. */
export function decodeText(bytes: Uint8Array): string {
  return decoder.decode(bytes);
}

/** Non-empty lines of `text` (LF or CRLF separated). */
export function lines(text: string): string[] {
  return text.split(/\r?\n/).filter((l) => l !== '');
}

/** An `AppError` raised by the read engine itself (not classified from git's stderr). */
export function engineError(
  code: AppError['code'],
  key: string,
  fallback: string,
  params: Readonly<Record<string, string | number>> = {},
  details: Readonly<Record<string, unknown>> = {},
): AppError {
  return AppError.create({
    code,
    message: { key: `error.readEngine.${key}`, fallback, params },
    details,
  });
}

/** `err(engineError(...))`. */
export function engineErr(
  code: AppError['code'],
  key: string,
  fallback: string,
  params: Readonly<Record<string, string | number>> = {},
  details: Readonly<Record<string, unknown>> = {},
): Result<never> {
  return err(engineError(code, key, fallback, params, details));
}

/** The streaming parser shape the engine drives (every `StreamingParserBase` matches it). */
export interface DrivenParser<T> {
  push(chunk: Uint8Array): readonly T[];
  end(): Result<readonly T[]>;
  /** The latched parse error, once one occurred. */
  readonly error?: AppError | undefined;
}

/** How {@link streamParsed} turns parsed records into stream items. */
export interface StreamPipeline<T, U> {
  /** Maps a record to an item; `undefined` drops it (client-side filtering). */
  readonly map: (record: T) => U | undefined;
  /** Items to drop after mapping (client-side `skip`). */
  readonly skip?: number;
  /** Stop (and kill git) after this many items (client-side `limit`). */
  readonly limit?: number;
  /**
   * Called when git fails; returning a Result replaces the failure (e.g. an unborn HEAD read as
   * an empty history). `delivered` is the number of items already pushed.
   */
  readonly onGitError?: (error: AppError, delivered: number) => Result<StreamSummary> | undefined;
}

/**
 * Runs a command and streams its parsed output as a back-pressured, cancellable
 * {@link ResultStream}. The command is built and spawned lazily, on the first `next()`.
 *
 * Cancellation (`cancel()`, `break`, `o.signal`) kills git (read commands are `kill`-class). A
 * parse error stops the stream with `ParseError`; a git failure with the classified error (both
 * carry `partial` when items were already delivered). Reaching `limit` stops git early and
 * completes successfully.
 */
export function streamParsed<T, U>(
  ctx: ReadContext,
  build: () => Promise<Result<GitCommand>> | Result<GitCommand>,
  parser: DrivenParser<T>,
  pipeline: StreamPipeline<T, U>,
  o?: CallOptions,
): ResultStream<U> {
  return createResultStream<U>(
    async (push, signal): Promise<Result<StreamSummary>> => {
      const cmd = await build();
      if (!cmd.ok) return cmd;
      if (isAborted(signal)) return err(abortReason(signal));
      if (pipeline.limit !== undefined && pipeline.limit <= 0)
        return ok({ count: 0, partial: false });
      const git = ctx.executor.stream(cmd.value, { ...o, signal });
      let count = 0;
      let skipped = 0;
      // Mutated inside `emit`; an object keeps the flow analysis from narrowing it to false.
      const state = { full: false };
      const emit = async (records: readonly T[]): Promise<void> => {
        for (const record of records) {
          if (state.full || isAborted(signal)) return;
          const item = pipeline.map(record);
          if (item === undefined) continue;
          if (pipeline.skip !== undefined && skipped < pipeline.skip) {
            skipped++;
            continue;
          }
          await push(item);
          count++;
          if (pipeline.limit !== undefined && count >= pipeline.limit) state.full = true;
        }
      };
      for await (const chunk of git.stdout) {
        await emit(parser.push(chunk));
        if (state.full || isAborted(signal) || parser.error !== undefined) {
          // Cancelling stdout kills the read-only git process (also when git already closed
          // stdout but has not exited yet).
          git.stdout.cancel();
          break;
        }
      }
      if (isAborted(signal)) return err(abortReason(signal));
      if (parser.error !== undefined) return err(parser.error);
      if (state.full) return ok({ count, partial: false });
      const done = await git.stdout.completion;
      if (!done.ok) {
        const replaced = pipeline.onGitError?.(done.error, count);
        return replaced ?? done;
      }
      const tail = parser.end();
      if (!tail.ok) return tail;
      await emit(tail.value);
      if (isAborted(signal)) return err(abortReason(signal));
      return ok({ count, partial: false });
    },
    o?.signal === undefined ? {} : { signal: o.signal },
  );
}

/** Reads `signal.aborted` through a call, so checks after an await are not narrowed away. */
function isAborted(signal: AbortSignal): boolean {
  return signal.aborted;
}

/** A stream that completes at once with `result` (validation failures, empty walks). */
export function settledStream<T>(result: Result<StreamSummary>): ResultStream<T> {
  return createResultStream<T>(() => Promise.resolve(result));
}

/**
 * Runs `task` over `items` with at most `limit` in flight, keeping input order in the output.
 * Stops starting new tasks after the first Err and returns it.
 */
export async function mapLimit<A, B>(
  items: readonly A[],
  limit: number,
  task: (item: A, index: number) => AsyncResult<B>,
): AsyncResult<B[]> {
  const out: B[] = new Array<B>(items.length);
  let next = 0;
  let failure: AppError | undefined;
  const worker = async (): Promise<void> => {
    while (failure === undefined && next < items.length) {
      const i = next++;
      // `i` is below items.length, checked by the loop condition.
      const r = await task(items[i] as A, i);
      if (!r.ok) {
        failure ??= r.error;
        return;
      }
      out[i] = r.value;
    }
  };
  const workers: Promise<void>[] = [];
  for (let w = 0; w < Math.max(1, Math.min(limit, items.length)); w++) workers.push(worker());
  await Promise.all(workers);
  return failure === undefined ? ok(out) : err(failure);
}

/** True for the errors a caller asked for (abort, deadline), which must always propagate. */
export function isAbort(e: AppError): boolean {
  return e.code === 'Cancelled' || e.code === 'Timeout';
}

/**
 * A ResultStream over a source stream created on the first `next()` by `open` (which may fail
 * before any record, e.g. while resolving revisions). Records and the outcome are forwarded;
 * cancelling the outer stream cancels the source.
 */
export function forwardStream<T>(
  open: (signal: AbortSignal) => AsyncResult<ResultStream<T>>,
  o?: CallOptions,
): ResultStream<T> {
  return createResultStream<T>(
    async (push, signal): Promise<Result<StreamSummary>> => {
      const source = await open(signal);
      if (!source.ok) return source;
      if (isAborted(signal)) {
        source.value.cancel();
        return err(abortReason(signal));
      }
      const stop = onAbort(signal, () => {
        source.value.cancel();
      });
      let count = 0;
      try {
        for await (const item of source.value) {
          await push(item);
          count++;
          if (isAborted(signal)) break;
        }
      } finally {
        stop.release();
      }
      if (isAborted(signal)) return err(abortReason(signal));
      const done = await source.value.completion;
      return done.ok ? ok({ count, partial: false }) : done;
    },
    o?.signal === undefined ? {} : { signal: o.signal },
  );
}
