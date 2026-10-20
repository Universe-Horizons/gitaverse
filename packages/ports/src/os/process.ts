/**
 * Process spawning port (architecture.md §5). Implemented by `adapter-node`
 * (`NodeProcessSpawner`) and by the fakes in `@git-averse/testing`.
 */
import type { CallOptions, Result } from '@git-averse/kernel';

/** What to run. Nothing is inherited implicitly: `env` is the complete child environment. */
export interface ProcessSpec {
  /** Absolute path (or bare name resolved by the adapter on `PATH`) of the program. */
  readonly executable: string;
  /** Arguments passed verbatim (no shell, no quoting). */
  readonly args: readonly string[];
  /** Working directory; the adapter's process cwd when absent. */
  readonly cwd?: string;
  /** The complete environment of the child. */
  readonly env: Readonly<Record<string, string>>;
  /**
   * Bytes written to stdin and then closed, or `'ignore'` for no stdin. When absent the pipe
   * stays open for {@link ChildProcessHandle.writeStdin}.
   */
  readonly stdin?: Uint8Array | 'ignore';
  /** Windows only: do not create a console window. */
  readonly windowsHide?: boolean;
}

/** How a child ended: an exit code, or the signal that killed it (`code` is then `null`). */
export interface ProcessExit {
  readonly code: number | null;
  readonly signal: string | null;
}

/** How to stop a child: SIGTERM to the process, or the whole process tree (taskkill /T on Windows). */
export type KillMode = 'graceful' | 'tree';

/**
 * A running child process.
 *
 * `stdout` and `stderr` are single-consumer byte streams that end when the pipe closes; they
 * apply back-pressure (the adapter pauses the pipe while the consumer is not reading). `exit`
 * never rejects.
 */
export interface ChildProcessHandle {
  /** OS process id, absent when the process failed to start or the fake has none. */
  readonly pid?: number;
  readonly stdout: AsyncIterable<Uint8Array>;
  readonly stderr: AsyncIterable<Uint8Array>;
  readonly exit: Promise<ProcessExit>;
  /** Writes to stdin, resolving when the data was flushed (or the pipe closed). */
  writeStdin(data: Uint8Array): Promise<void>;
  /** Closes stdin; idempotent. */
  closeStdin(): void;
  /** Requests termination; idempotent and never throws. */
  kill(mode: KillMode): void;
}

/**
 * Starts child processes.
 *
 * Cancellation: when `o.signal` aborts, the adapter kills the child (`'tree'`); the caller still
 * observes `exit`.
 */
export interface ProcessSpawnerPort {
  /**
   * Spawns `spec` synchronously.
   *
   * @returns Err with `NotFound` when the executable does not exist, `Io` for other spawn
   * failures, `Cancelled` when `o.signal` is already aborted.
   */
  spawn(spec: ProcessSpec, o?: CallOptions): Result<ChildProcessHandle>;
}
