/**
 * Runs one network command: askpass and proxy environment, `kill` cancellation class, progress
 * parsing, the stall watchdog and the stale lock policy after a kill.
 */
import type { GitCommand, GitCommandBuilder } from '@git-averse/git-cli-exec';
import {
  AppError,
  err,
  linkSignals,
  ok,
  type AsyncResult,
  type Release,
  type Result,
} from '@git-averse/kernel';

import { ProgressParser } from '../progress-parser.js';
import type { NetworkOptions } from '../types.js';

import {
  aborted,
  callOptions,
  recode,
  refine,
  type Refinement,
  type RemoteContext,
} from './context.js';
import { removeNewLocks, scanLocks, type LockScope } from './locks.js';
import type { OperationControl } from './operation.js';
import { checkAskpassEnv, proxyEnv } from './validate.js';

/** Default of the network watchdog (ms without any output). */
export const defaultStallTimeoutMs = 120_000;

const defaultMaxOutput = 256 * 1024 * 1024;

/** Transport messages the shared classifier leaves generic (git 2.39–2.47, `LC_ALL=C`). */
export const networkRules: readonly Refinement[] = [
  {
    id: 'remoteRepositoryMissing',
    pattern:
      /^fatal: repository '[^']*' (?:does not exist|not found)|^fatal: remote error: (?:no such repository|repository not found)|^remote: Repository not found\./m,
    code: 'NotFound',
    fallback: 'The remote repository does not exist.',
    reason: 'remoteRepositoryMissing',
  },
];

/** What a network command needs besides its builder. */
export interface NetworkSpec {
  readonly builder: GitCommandBuilder;
  readonly o: NetworkOptions | undefined;
  /** Progress sink and consumer cancellation; absent for commands without `--progress`. */
  readonly control?: OperationControl;
  /** Locks the command may leave behind when killed. */
  readonly lockScope?: LockScope;
}

/** A finished network command (its exit code was one the builder expected). */
export interface NetworkOutcome {
  readonly cmd: GitCommand;
  readonly exitCode: number;
  readonly stdout: Uint8Array;
  /** Decoded stderr tail. */
  readonly stderr: string;
}

const encoder = new TextEncoder();

/** Applies the askpass and proxy environment and the `kill` cancellation class. */
export function networkBuilder(
  b: GitCommandBuilder,
  o: NetworkOptions | undefined,
): Result<GitCommandBuilder> {
  let out = b.cancellable('kill');
  if (o?.askpass !== undefined) {
    const env = checkAskpassEnv(o.askpass.env);
    if (!env.ok) return env;
    out = out.env(env.value);
  }
  if (o?.proxy !== undefined) {
    const env = proxyEnv(o.proxy);
    if (!env.ok) return env;
    out = out.env(env.value);
  }
  return ok(out);
}

function concat(chunks: readonly Uint8Array[], size: number): Uint8Array {
  const out = new Uint8Array(size);
  let at = 0;
  for (const c of chunks) {
    out.set(c, at);
    at += c.length;
  }
  return out;
}

/**
 * Runs the command and returns its output, or the classified failure.
 *
 * - The watchdog kills the process tree when neither stream produced output for
 *   `stallTimeoutMs` while no askpass prompt is pending; the error is `Timeout` with
 *   `details.reason: 'networkStalled'`. The timer starts when the command is submitted, so time
 *   spent waiting for a scheduler slot counts too.
 * - After a kill (`Cancelled` or `Timeout`) the lock policy of `locks.ts` runs for
 *   `spec.lockScope`.
 */
export async function runNetwork(
  ctx: RemoteContext,
  spec: NetworkSpec,
): AsyncResult<NetworkOutcome> {
  const stop = aborted(spec.o);
  if (stop !== undefined) return stop;
  const configured = networkBuilder(spec.builder, spec.o);
  if (!configured.ok) return configured;
  const cmd = configured.value.build();
  if (cmd.rejected !== undefined) return err(cmd.rejected);

  const { clock, fs, logger } = ctx;
  const before =
    spec.lockScope === undefined ? undefined : await scanLocks(fs, ctx.path, spec.lockScope);
  const spawnedAt = clock.now();

  const stallMs = spec.o?.stallTimeoutMs ?? ctx.deps.stallTimeoutMs ?? defaultStallTimeoutMs;
  const watchdog = new AbortController();
  const watch = { stalled: false };
  let timer: Release | undefined;
  const arm = (): void => {
    timer?.release();
    timer = undefined;
    if (!Number.isFinite(stallMs) || stallMs <= 0 || watchdog.signal.aborted) return;
    timer = clock.setTimeout(() => {
      timer = undefined;
      if ((spec.o?.askpass?.pending ?? 0) > 0) {
        arm();
        return;
      }
      watch.stalled = true;
      watchdog.abort(AppError.timeout(stallMs));
    }, stallMs);
  };
  arm();
  const linked = linkSignals(spec.o?.signal, spec.control?.signal, watchdog.signal);

  const stream = ctx.deps.executor.stream(cmd, callOptions(spec.o, linked.signal));
  const parser = new ProgressParser();
  const control = spec.control;
  const readStderr = (async () => {
    for await (const piece of stream.stderr) {
      arm();
      if (control === undefined) continue;
      for (const event of parser.push(encoder.encode(piece))) control.emit(event);
    }
    const tail = parser.end();
    if (tail.ok && control !== undefined) for (const event of tail.value) control.emit(event);
  })();

  const limit = ctx.deps.maxOutputBytes ?? defaultMaxOutput;
  const chunks: Uint8Array[] = [];
  let size = 0;
  let overflow = false;
  for await (const chunk of stream.stdout) {
    arm();
    if (size + chunk.length > limit) {
      overflow = true;
      stream.stdout.cancel();
      break;
    }
    chunks.push(chunk);
    size += chunk.length;
  }
  const done = await stream.done;
  await readStderr;
  timer?.release();
  timer = undefined;
  linked.release();

  if (overflow) {
    return err(
      AppError.create({
        code: 'Io',
        message: {
          key: 'error.git.outputTooLarge',
          fallback: 'git {subcommand} produced more than {limit} bytes of output.',
          params: { subcommand: cmd.subcommand, limit },
        },
        details: { reason: 'outputTooLarge', command: cmd.redactedArgv },
      }),
    );
  }
  if (!done.ok) {
    let error = refine(done.error, networkRules);
    if (watch.stalled && error.code === 'Timeout') {
      error = recode(error, 'Timeout', 'networkStalled', 'The remote stopped responding.', {
        reason: 'networkStalled',
        stallTimeoutMs: stallMs,
      });
    }
    if (
      (error.code === 'Cancelled' || error.code === 'Timeout') &&
      spec.lockScope !== undefined &&
      before !== undefined
    ) {
      await removeNewLocks(fs, ctx.path, logger, spec.lockScope, before, spawnedAt);
    }
    return err(error);
  }
  return ok({
    cmd,
    exitCode: done.value.exitCode,
    stdout: concat(chunks, size),
    stderr: done.value.stderr,
  });
}
