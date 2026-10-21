/**
 * Runs a child process to completion through `ProcessSpawnerPort`, capturing bounded output.
 */
import {
  AppError,
  abortReason,
  err,
  linkSignals,
  ok,
  timeoutSignal,
  type AsyncResult,
  type CallOptions,
  type TimerSource,
} from '@git-averse/kernel';
import type { ProcessSpawnerPort } from '@git-averse/ports';

/** What a finished child left behind. `code` is `null` when a signal ended it. */
export interface Captured {
  readonly stdout: string;
  readonly stderr: string;
  readonly code: number | null;
  readonly signal: string | null;
}

/** Everything needed to run one child. */
export interface RunSpec {
  readonly spawner: ProcessSpawnerPort;
  readonly clock?: TimerSource | undefined;
  readonly executable: string;
  readonly args: readonly string[];
  readonly env: Readonly<Record<string, string>>;
  readonly cwd?: string | undefined;
  /** Bytes for stdin (then closed); absent: no stdin. */
  readonly stdin?: Uint8Array | undefined;
}

/** Output kept per stream; more makes the call fail instead of exhausting memory. */
const MAX_STDOUT_BYTES = 8 * 1024 * 1024;
const MAX_STDERR_BYTES = 256 * 1024;

const decoder = new TextDecoder('utf-8', { fatal: false });

async function drain(stream: AsyncIterable<Uint8Array>, limit: number, onOverflow: () => void) {
  const chunks: Uint8Array[] = [];
  let total = 0;
  let overflow = false;
  for await (const chunk of stream) {
    if (overflow) continue;
    total += chunk.length;
    if (total > limit) {
      overflow = true;
      onOverflow();
      continue;
    }
    chunks.push(chunk);
  }
  const bytes = new Uint8Array(overflow ? 0 : total);
  let at = 0;
  for (const c of chunks) {
    bytes.set(c, at);
    at += c.length;
  }
  return { text: decoder.decode(bytes), overflow };
}

const aborted = (signal: AbortSignal | undefined): AppError | undefined =>
  signal?.aborted === true ? abortReason(signal) : undefined;

/** Variables of `base` without those named in `names` (any casing when `foldCase`). */
export function withoutVariables(
  base: Readonly<Record<string, string>>,
  names: readonly string[],
  foldCase: boolean,
): Record<string, string> {
  const drop = new Set(foldCase ? names.map((n) => n.toUpperCase()) : names);
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(base)) {
    if (!drop.has(foldCase ? k.toUpperCase() : k)) out[k] = v;
  }
  return out;
}

/**
 * Runs the child. Err: `NotFound` (no such executable), `Io` (spawn failure, too much output),
 * `Cancelled` / `Timeout`. A non-zero exit is an Ok result: callers interpret the status.
 */
export async function runToCompletion(
  spec: RunSpec,
  o: CallOptions | undefined,
): AsyncResult<Captured> {
  const deadline =
    spec.clock !== undefined && o?.timeoutMs !== undefined
      ? timeoutSignal(spec.clock, Math.max(0, o.timeoutMs))
      : undefined;
  const linked = linkSignals(o?.signal, deadline?.signal);
  try {
    const callOptions: CallOptions = {
      signal: linked.signal,
      ...(o?.priority === undefined ? {} : { priority: o.priority }),
      ...(o?.correlationId === undefined ? {} : { correlationId: o.correlationId }),
      ...(deadline === undefined && o?.timeoutMs !== undefined ? { timeoutMs: o.timeoutMs } : {}),
    };
    return await capture(spec, callOptions);
  } finally {
    linked.release();
    deadline?.release();
  }
}

async function capture(spec: RunSpec, o: CallOptions): AsyncResult<Captured> {
  const before = aborted(o.signal);
  if (before !== undefined) return err(before);
  const spawned = spec.spawner.spawn(
    {
      executable: spec.executable,
      args: spec.args,
      env: spec.env,
      ...(spec.cwd === undefined ? {} : { cwd: spec.cwd }),
      stdin: spec.stdin ?? 'ignore',
      windowsHide: true,
    },
    o,
  );
  if (!spawned.ok) {
    const e = spawned.error;
    if (e.code === 'NotFound' || e.code === 'Cancelled' || e.code === 'Timeout') return spawned;
    return err(
      AppError.create({
        code: 'Io',
        message: {
          key: 'error.credentials.spawn',
          fallback: 'Could not start {program}.',
          params: { program: spec.executable },
        },
        details: { command: spec.args },
        cause: e,
      }),
    );
  }
  const child = spawned.value;
  const state = { overflow: false };
  try {
    const [out, errOut, exit] = await Promise.all([
      drain(child.stdout, MAX_STDOUT_BYTES, () => {
        state.overflow = true;
        child.kill('tree');
      }),
      drain(child.stderr, MAX_STDERR_BYTES, () => undefined),
      child.exit,
    ]);
    const after = aborted(o.signal);
    if (after !== undefined) return err(after);
    if (state.overflow) {
      return err(
        AppError.create({
          code: 'Io',
          message: {
            key: 'error.credentials.tooMuchOutput',
            fallback: '{program} produced too much output.',
            params: { program: spec.executable },
          },
        }),
      );
    }
    return ok({ stdout: out.text, stderr: errOut.text, code: exit.code, signal: exit.signal });
  } catch (e: unknown) {
    // The port promises non-rejecting streams; a throw here is an adapter defect reported as Io.
    return err(
      AppError.create({
        code: 'Io',
        message: {
          key: 'error.credentials.failed',
          fallback: '{program} failed.',
          params: { program: spec.executable },
        },
        details: { command: spec.args },
        cause: e,
      }),
    );
  }
}
