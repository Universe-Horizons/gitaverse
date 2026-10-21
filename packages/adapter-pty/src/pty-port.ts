/**
 * Pseudo-terminal port types. Declared here because `@git-averse/ports` has no `PtyPort` yet
 * (see the deviations in `index.ts`); the shapes are plain structural interfaces so they can
 * move to `ports` unchanged.
 */
import type { CallOptions, Release, Result } from '@git-averse/kernel';

/** The program started inside the pty. `args` are passed verbatim (no shell, no quoting). */
export interface ShellSpec {
  /** Absolute path, or a bare name resolved on `PATH` by the OS. */
  readonly executable: string;
  readonly args?: readonly string[];
}

/** Options of {@link PtyPort.spawn}. */
export interface PtySpawnOptions {
  /** Working directory; must be an existing directory. */
  readonly cwd: string;
  /**
   * Extra variables for the shell. The shell never inherits the host environment wholesale:
   * only an allowlist of the inherited variables is passed, and these entries are added on top.
   */
  readonly env?: Readonly<Record<string, string>>;
  /** Initial width in character cells (default 80). */
  readonly cols?: number;
  /** Initial height in character cells (default 24). */
  readonly rows?: number;
}

/** How the pty process ended. */
export interface PtyExit {
  readonly exitCode: number;
  /** Signal number that ended the process, when it was signalled. */
  readonly signal?: number;
}

/** A running pseudo-terminal session. */
export interface PtyHandle {
  readonly pid: number;
  readonly cols: number;
  readonly rows: number;
  /**
   * Subscribes to output (decoded UTF-8; sequences split across reads are reassembled).
   * Returns a release handle. Output produced while nobody listens is dropped.
   */
  onData(listener: (chunk: string) => void): Release;
  /** Subscribes to the exit; a listener added after the exit is called asynchronously once. */
  onExit(listener: (exit: PtyExit) => void): Release;
  /** Resolves when the process ended; never rejects. */
  readonly exit: Promise<PtyExit>;
  /** Writes keyboard input. Err `PreconditionFailed` after the exit. */
  write(data: string): Result<void>;
  /** Resizes the terminal. Err `InvalidArgument` for non-integer or out-of-range sizes. */
  resize(cols: number, rows: number): Result<void>;
  /** Terminates the process; idempotent, never throws. */
  kill(signal?: 'SIGTERM' | 'SIGKILL' | 'SIGHUP' | 'SIGINT'): void;
}

/** Starts pseudo-terminal sessions. */
export interface PtyPort {
  /**
   * @returns Err `InvalidArgument` (bad size, cwd or environment), `NotFound` (missing cwd or
   * executable), `Unsupported` (native module unavailable), `Io` (other spawn failures),
   * `Cancelled` (`o.signal` aborted). Aborting `o.signal` later kills the process.
   */
  spawn(shell: ShellSpec, options: PtySpawnOptions, o?: CallOptions): Result<PtyHandle>;
}
