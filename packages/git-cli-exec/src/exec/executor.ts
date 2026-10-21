/**
 * `GitExecutor`: runs a `GitCommand` through the scheduler and the process spawner, with
 * timeouts, cancellation classes and stderr classification (architecture.md §9.2, §10, §11).
 */
import {
  AbortedError,
  AppError,
  abortReason,
  createResultStream,
  deferred,
  err,
  linkSignals,
  ok,
  onAbort,
  timeoutSignal,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Metrics,
  type Release,
  type Result,
  type ResultStream,
} from '@git-averse/kernel';
import type {
  ChildProcessHandle,
  ClockPort,
  ProcessExit,
  ProcessSpawnerPort,
} from '@git-averse/ports';

import { validateCommand, type GitCommand } from '../command/git-command.js';
import type { StderrClassifier } from '../errors/stderr-classifier.js';

import type { ProcessScheduler } from './scheduler.js';
import { TextQueue, TextTail, concatBytes } from './text-queue.js';

/** Result of {@link GitExecutor.run}. */
export interface GitOutput {
  readonly stdout: Uint8Array;
  /** Decoded stderr (UTF-8, lossy); the last 256 KiB when longer. */
  readonly stderr: string;
  readonly exitCode: number;
  /** Milliseconds from spawn to exit (monotonic clock). */
  readonly durationMs: number;
}

/** Outcome of a streamed command (stdout went to the stream). */
export interface GitOutputMeta {
  readonly exitCode: number;
  readonly durationMs: number;
  /** Decoded stderr tail (the last 256 KiB). */
  readonly stderr: string;
}

/** Writer for a command built with `interactiveStdin()`. */
export interface GitStdin {
  /** Writes once the process runs; resolves when flushed, or at once after exit/close. */
  write(data: Uint8Array | string): Promise<void>;
  /** Closes stdin (EOF); idempotent. */
  close(): void;
}

/** Live view of a streamed command. */
export interface GitStream {
  /**
   * stdout chunks. Iterate it (or `cancel()` it): an unread pipe eventually blocks git.
   * `completion` mirrors `done`. Cancelling kills a `kill`-class command; other classes keep
   * running with their output discarded.
   */
  readonly stdout: ResultStream<Uint8Array>;
  /** Decoded stderr chunks as they arrive (hook output, progress); optional to consume. */
  readonly stderr: AsyncIterable<string>;
  /** The command's outcome; settles after the process exited. */
  readonly done: Promise<Result<GitOutputMeta>>;
  /** Additive: stdin of an `interactiveStdin()` command (a no-op writer otherwise). */
  readonly stdin: GitStdin;
}

/** Options of {@link GitExecutor.run}. */
export interface RunOptions extends CallOptions {
  /**
   * Upper bound of buffered stdout (default 256 MiB). Beyond it the process is killed and the
   * call fails with `Io` (`details.reason: 'outputTooLarge'`); use `stream()` for big output.
   */
  readonly maxStdoutBytes?: number;
}

/** What decorators and consumers depend on: anything that runs and streams git commands. */
export interface GitRunner {
  run(cmd: GitCommand, o?: RunOptions): AsyncResult<GitOutput>;
  stream(cmd: GitCommand, o?: CallOptions): GitStream;
}

/** Dependencies of {@link GitExecutor}. */
export interface GitExecutorDeps {
  readonly spawner: ProcessSpawnerPort;
  readonly scheduler: ProcessScheduler;
  readonly clock: ClockPort;
  readonly logger: Logger;
  readonly metrics: Metrics;
  readonly classifier: StderrClassifier;
  /** Additive: delay before the single retry of a read-only command on `IndexLocked` (default 100). */
  readonly indexLockRetryDelayMs?: number;
  /**
   * Additive: after the process exited, how long to keep reading pipes that a lingering
   * grandchild still holds open (default 2000).
   */
  readonly exitGraceMs?: number;
}

const stderrKeepChars = 256 * 1024;
const stderrQueueChars = 1024 * 1024;
const defaultMaxStdout = 256 * 1024 * 1024;
const utf8 = new TextEncoder();

/** Why our side ended a process early. */
type Interruption =
  | { readonly kind: 'timeout'; readonly ms: number }
  | { readonly kind: 'cancel'; readonly error: AppError; readonly mode: 'kill' | 'cooperative' }
  | { readonly kind: 'overflow'; readonly limit: number };

/** One spawned process and everything needed to settle its outcome. */
class Running {
  readonly cmd: GitCommand;
  readonly child: ChildProcessHandle;
  readonly startedAt: number;
  readonly stderrQueue = new TextQueue(stderrQueueChars);
  readonly stderrTail = new TextTail(stderrKeepChars);
  readonly stderrDone: Promise<void>;
  interruption: Interruption | undefined;
  #exited: ProcessExit | undefined;
  readonly #releases: Release[] = [];

  constructor(cmd: GitCommand, child: ChildProcessHandle, startedAt: number) {
    this.cmd = cmd;
    this.child = child;
    this.startedAt = startedAt;
    void child.exit.then((e) => {
      this.#exited = e;
    });
    this.stderrDone = this.#drainStderr();
  }

  get exited(): boolean {
    return this.#exited !== undefined;
  }

  addRelease(r: Release): void {
    this.#releases.push(r);
  }

  releaseAll(): void {
    for (const r of this.#releases.splice(0)) r.release();
  }

  interrupt(i: Interruption, mode: 'tree' | 'graceful'): void {
    this.interruption ??= i;
    this.child.kill(mode);
  }

  async #drainStderr(): Promise<void> {
    const decoder = new TextDecoder('utf-8', { fatal: false });
    try {
      for await (const chunk of this.child.stderr) {
        const text = decoder.decode(chunk, { stream: true });
        this.stderrTail.append(text);
        this.stderrQueue.push(text);
      }
    } finally {
      const rest = decoder.decode();
      this.stderrTail.append(rest);
      this.stderrQueue.push(rest);
      this.stderrQueue.end();
    }
  }
}

/** Waits for `p`, or at most `ms` on `clock`. */
function within(clock: ClockPort, p: Promise<unknown>, ms: number): Promise<void> {
  return new Promise<void>((resolve) => {
    const t = clock.setTimeout(resolve, ms);
    void p.then(
      () => {
        t.release();
        resolve();
      },
      () => {
        t.release();
        resolve();
      },
    );
  });
}

/**
 * Runs git commands.
 *
 * Every call: validates the command again (`InvalidArgument` without spawning), waits for a
 * scheduler slot at `o.priority` (default `visible`), spawns without a shell, enforces the
 * command's deadline (`cmd.timeoutMs` from spawn, `o.timeoutMs` from the call), and maps the
 * exit status: an expected exit code is success, anything else goes through the
 * `StderrClassifier`.
 *
 * Cancellation (`o.signal`): while queued the command never spawns and the call returns
 * `Cancelled`; while running it follows `cmd.cancellable` (`kill` kills the process tree and
 * returns `Cancelled`; `cooperative` asks git to terminate; `queued-only` lets it finish and
 * returns the real outcome). Timeouts always kill and return `Timeout`.
 *
 * A read-only command that fails with `IndexLocked` is retried once after a short delay.
 */
export class GitExecutor implements GitRunner {
  readonly #d: GitExecutorDeps;
  readonly #retryDelay: number;
  readonly #grace: number;

  constructor(deps: GitExecutorDeps) {
    this.#d = deps;
    this.#retryDelay = deps.indexLockRetryDelayMs ?? 100;
    this.#grace = deps.exitGraceMs ?? 2000;
  }

  /**
   * Runs `cmd` to completion, buffering stdout.
   *
   * @returns Ok with the output when the exit code is expected; Err with `InvalidArgument`
   * (rejected command), `GitNotFound` (missing executable), `Cancelled`, `Timeout`, `Io`
   * (spawn failure or `maxStdoutBytes` exceeded) or the classified git failure.
   */
  async run(cmd: GitCommand, o?: RunOptions): AsyncResult<GitOutput> {
    const first = await this.#runOnce(cmd, o);
    if (first.ok || first.error.code !== 'IndexLocked' || !cmd.readOnly) return first;
    this.#d.metrics.counter('git.retry', { reason: 'indexLock' }).inc();
    const waited = await this.#sleep(this.#retryDelay, o?.signal);
    if (!waited.ok) return waited;
    return this.#runOnce(cmd, o);
  }

  /**
   * Starts `cmd` and exposes its output as it arrives. Scheduling and spawning begin
   * immediately; `done` settles once the process exited (even if stdout is never iterated,
   * as long as git is not blocked on a full pipe).
   */
  stream(cmd: GitCommand, o?: CallOptions): GitStream {
    const started = this.#start(cmd, o);
    const done = deferred<Result<GitOutputMeta>>();
    const stderrOut = new TextQueue(stderrQueueChars);
    let consumerGone = false;
    let producing = false;

    void started.then(async (r) => {
      if (!r.ok) {
        stderrOut.end();
        done.resolve(err(r.error));
        return;
      }
      const running = r.value;
      void (async () => {
        for await (const t of running.stderrQueue) stderrOut.push(t);
        stderrOut.end();
      })();
      done.resolve(await this.#finish(running, () => ''));
    });

    /** The stdout consumer is gone: kill a `kill`-class command, otherwise drain its output. */
    const abandon = (reason: AppError): void => {
      if (consumerGone) return;
      consumerGone = true;
      void started.then(async (r) => {
        if (!r.ok) return;
        const running = r.value;
        if (running.cmd.cancellable === 'kill') {
          running.interrupt({ kind: 'cancel', error: reason, mode: 'kill' }, 'tree');
        }
        if (!producing) {
          // Nobody reads stdout: drain it so that git never blocks on a full pipe.
          await drain(running.child.stdout);
        }
      });
    };

    const inner = createResultStream<Uint8Array>(
      async (push, signal) => {
        producing = true;
        const r = await started;
        if (!r.ok) return err(r.error);
        const running = r.value;
        const stopWatch = onAbort(signal, () => {
          abandon(abortReason(signal));
        });
        let count = 0;
        try {
          // After the consumer left, a non-kill command keeps running: the loop drains its
          // output (without pushing) so that git is never blocked on a full pipe.
          for await (const chunk of running.child.stdout) {
            if (consumerGone) continue;
            await push(chunk);
            count++;
          }
        } finally {
          stopWatch.release();
        }
        const outcome = await done.promise;
        return outcome.ok ? ok({ count, partial: false }) : err(outcome.error);
      },
      o?.signal === undefined ? {} : { signal: o.signal },
    );
    const stdout: ResultStream<Uint8Array> = {
      completion: inner.completion,
      cancel: () => {
        abandon(AppError.cancelled());
        inner.cancel();
      },
      [Symbol.asyncIterator]: () => inner[Symbol.asyncIterator](),
    };
    if (o?.signal !== undefined) {
      const signal = o.signal;
      // An external abort also releases stdout when it was never iterated.
      const watch = onAbort(signal, () => {
        abandon(abortReason(signal));
      });
      void done.promise.then(() => {
        watch.release();
      });
    }

    const stdin: GitStdin = {
      write: async (data) => {
        const r = await started;
        if (!r.ok) return;
        await r.value.child.writeStdin(typeof data === 'string' ? utf8.encode(data) : data);
      },
      close: () => {
        void started.then((r) => {
          if (r.ok) r.value.child.closeStdin();
        });
      },
    };

    return { stdout, stderr: stderrOut, done: done.promise, stdin };
  }

  async #runOnce(cmd: GitCommand, o?: RunOptions): AsyncResult<GitOutput> {
    const started = await this.#start(cmd, o);
    if (!started.ok) return started;
    const running = started.value;
    const limit = o?.maxStdoutBytes ?? defaultMaxStdout;
    const chunks: Uint8Array[] = [];
    let size = 0;
    const iterator = running.child.stdout[Symbol.asyncIterator]();
    const reading = (async () => {
      for (;;) {
        const next = await iterator.next();
        if (next.done === true) return;
        if (running.interruption?.kind === 'overflow') continue;
        if (size + next.value.length > limit) {
          running.interrupt({ kind: 'overflow', limit }, 'tree');
          continue;
        }
        chunks.push(next.value);
        size += next.value.length;
      }
    })();
    const outcome = await this.#finish(
      running,
      () => decodeTail(chunks, size),
      reading,
      () => {
        void iterator.return?.();
      },
    );
    if (!outcome.ok) return outcome;
    return ok({
      stdout: concatBytes(chunks, size),
      stderr: outcome.value.stderr,
      exitCode: outcome.value.exitCode,
      durationMs: outcome.value.durationMs,
    });
  }

  /** Validates, waits for a slot and spawns. Owns the slot until the process exits. */
  async #start(cmd: GitCommand, o?: CallOptions): AsyncResult<Running> {
    const valid = validateCommand(cmd);
    if (!valid.ok) return valid;
    const { clock, scheduler, spawner, metrics } = this.#d;
    const deadline =
      o?.timeoutMs === undefined ? undefined : timeoutSignal(clock, Math.max(0, o.timeoutMs));
    const linked = linkSignals(o?.signal, deadline?.signal);
    const cleanup = (): void => {
      linked.release();
      deadline?.release();
    };
    let slot: Release;
    try {
      slot = await scheduler.acquire(
        {
          ...(cmd.repoId === undefined ? {} : { repoId: cmd.repoId }),
          priority: o?.priority ?? 'visible',
        },
        linked.signal,
      );
    } catch (e: unknown) {
      cleanup();
      if (e instanceof AbortedError) return err(withCommand(e.error, cmd));
      throw e;
    }
    if (linked.signal.aborted) {
      slot.release();
      cleanup();
      return err(withCommand(abortReason(linked.signal), cmd));
    }
    const spawned = spawner.spawn({
      executable: cmd.executable,
      args: cmd.args,
      ...(cmd.cwd === undefined ? {} : { cwd: cmd.cwd }),
      env: cmd.env,
      ...(cmd.interactiveStdin ? {} : { stdin: cmd.stdin ?? 'ignore' }),
      windowsHide: true,
    });
    if (!spawned.ok) {
      slot.release();
      cleanup();
      metrics.counter('git.spawn.failed', { subcommand: cmd.subcommand }).inc();
      return err(spawnError(spawned.error, cmd));
    }
    metrics.counter('git.spawn', { subcommand: cmd.subcommand }).inc();
    const running = new Running(cmd, spawned.value, clock.monotonic());
    running.addRelease({ release: cleanup });
    running.addRelease(slot);
    if (Number.isFinite(cmd.timeoutMs)) {
      const execDeadline = timeoutSignal(clock, cmd.timeoutMs);
      running.addRelease(execDeadline);
      running.addRelease(
        onAbort(execDeadline.signal, () => {
          running.interrupt({ kind: 'timeout', ms: cmd.timeoutMs }, 'tree');
        }),
      );
    }
    running.addRelease(
      onAbort(linked.signal, () => {
        const reason = abortReason(linked.signal);
        if (reason.code === 'Timeout') {
          const ms =
            typeof reason.details['timeoutMs'] === 'number' ? reason.details['timeoutMs'] : 0;
          running.interrupt({ kind: 'timeout', ms }, 'tree');
          return;
        }
        switch (cmd.cancellable) {
          case 'kill':
            running.interrupt({ kind: 'cancel', error: reason, mode: 'kill' }, 'tree');
            return;
          case 'cooperative':
            running.interrupt({ kind: 'cancel', error: reason, mode: 'cooperative' }, 'graceful');
            return;
          case 'queued-only':
            this.#d.logger.debug('git.cancel.ignored', {
              command: cmd.redactedArgv,
              reason: 'queued-only command already running',
            });
            return;
        }
      }),
    );
    return ok(running);
  }

  /** Awaits exit (and the pipes, within the grace period) and maps the outcome. */
  async #finish(
    running: Running,
    stdoutTail: () => string,
    reading: Promise<void> = Promise.resolve(),
    stopReading: () => void = () => undefined,
  ): AsyncResult<GitOutputMeta> {
    const { clock, classifier, logger, metrics } = this.#d;
    const { cmd } = running;
    let exit: ProcessExit;
    try {
      exit = await running.child.exit;
      const pipes = Promise.all([reading, running.stderrDone]);
      await within(clock, pipes, this.#grace);
      stopReading();
    } finally {
      running.releaseAll();
    }
    const durationMs = Math.max(0, clock.monotonic() - running.startedAt);
    const stderr = running.stderrTail.text;
    const i = running.interruption;
    let result: Result<GitOutputMeta>;
    if (i?.kind === 'timeout') {
      result = err(
        AppError.create({
          code: 'Timeout',
          message: {
            key: 'error.git.timeout',
            fallback: 'git {subcommand} timed out after {ms} ms.',
            params: { subcommand: cmd.subcommand, ms: i.ms },
          },
          details: { timeoutMs: i.ms, command: cmd.redactedArgv, stderrTail: stderr },
        }),
      );
    } else if (i?.kind === 'overflow') {
      result = err(
        AppError.create({
          code: 'Io',
          message: {
            key: 'error.git.outputTooLarge',
            fallback: 'git {subcommand} produced more than {limit} bytes of output.',
            params: { subcommand: cmd.subcommand, limit: i.limit },
          },
          details: { reason: 'outputTooLarge', command: cmd.redactedArgv },
        }),
      );
    } else if (
      i?.kind === 'cancel' &&
      (i.mode === 'kill' || exit.code === null || !cmd.expectedExit.includes(exit.code))
    ) {
      result = err(withCommand(i.error, cmd));
    } else if (exit.code !== null && cmd.expectedExit.includes(exit.code)) {
      result = ok({ exitCode: exit.code, durationMs, stderr });
    } else {
      const e = classifier.classify(cmd, exit.code, exit.signal, stderr, stdoutTail());
      logger.debug('git.failed', {
        command: cmd.redactedArgv,
        code: e.code,
        exitCode: exit.code,
        signal: exit.signal,
        durationMs,
      });
      result = err(e);
    }
    if (!result.ok) metrics.counter('git.failed', { code: result.error.code }).inc();
    return result;
  }

  /** Waits `ms` on the clock unless `signal` aborts first. */
  #sleep(ms: number, signal?: AbortSignal): AsyncResult<undefined> {
    return new Promise((resolve) => {
      let stop: Release | undefined;
      const timer = this.#d.clock.setTimeout(() => {
        stop?.release();
        resolve(ok(undefined));
      }, ms);
      if (signal !== undefined) {
        stop = onAbort(signal, () => {
          timer.release();
          resolve(err(abortReason(signal)));
        });
      }
    });
  }
}

function decodeTail(chunks: readonly Uint8Array[], size: number): string {
  const keep = 4096;
  if (size === 0) return '';
  const parts: Uint8Array[] = [];
  let n = 0;
  for (let k = chunks.length - 1; k >= 0 && n < keep; k--) {
    const c = chunks[k];
    if (c === undefined) continue;
    parts.unshift(c);
    n += c.length;
  }
  const bytes = concatBytes(parts, n);
  return new TextDecoder('utf-8', { fatal: false }).decode(
    bytes.subarray(Math.max(0, bytes.length - keep)),
  );
}

/** Reads `source` to its end, discarding the data. */
async function drain(source: AsyncIterable<Uint8Array>): Promise<void> {
  const it = source[Symbol.asyncIterator]();
  for (let n = await it.next(); n.done !== true; n = await it.next()) {
    // discarded
  }
}

function withCommand(e: AppError, cmd: GitCommand): AppError {
  if (e.details.command !== undefined) return e;
  return AppError.create({
    code: e.code,
    message: e.message,
    retryable: e.retryable,
    details: { ...e.details, command: cmd.redactedArgv },
    ...(e.cause === undefined ? {} : { cause: e.cause }),
  });
}

function spawnError(e: AppError, cmd: GitCommand): AppError {
  const path = e.details.path;
  if (e.code === 'NotFound' && (path === undefined || path === cmd.executable)) {
    return AppError.create({
      code: 'GitNotFound',
      message: {
        key: 'error.git.notFound',
        fallback: 'The git executable {executable} was not found.',
        params: { executable: cmd.executable },
      },
      details: { path: cmd.executable, command: cmd.redactedArgv },
      cause: e,
    });
  }
  return withCommand(e, cmd);
}
