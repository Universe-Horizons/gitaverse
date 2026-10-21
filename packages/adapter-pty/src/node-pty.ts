/** `PtyPort` over `node-pty`. */
import { accessSync, constants, statSync } from 'node:fs';
import { createRequire } from 'node:module';
import { isAbsolute, join, resolve } from 'node:path';

import {
  AppError,
  err,
  ok,
  onAbort,
  type CallOptions,
  type Release,
  type Result,
} from '@git-averse/kernel';
import type { EnvPort } from '@git-averse/ports';

import { buildPtyEnv } from './pty-env.js';
import type { PtyExit, PtyHandle, PtyPort, PtySpawnOptions, ShellSpec } from './pty-port.js';

/** The slice of node-pty that the adapter uses (also the seam for unit tests). */
export interface PtyBackendProcess {
  readonly pid: number;
  onData(listener: (data: string) => void): { dispose(): void };
  onExit(listener: (e: { exitCode: number; signal?: number }) => void): { dispose(): void };
  resize(cols: number, rows: number): void;
  write(data: string): void;
  kill(signal?: string): void;
}

/** Starts a backend process; throws on failure. */
export interface PtyBackend {
  spawn(
    file: string,
    args: string[],
    options: {
      name: string;
      cols: number;
      rows: number;
      cwd: string;
      env: Record<string, string>;
      encoding: 'utf8';
    },
  ): PtyBackendProcess;
}

/** Largest accepted terminal size in either dimension. */
export const MAX_PTY_SIZE = 1000;
export const DEFAULT_COLS = 80;
export const DEFAULT_ROWS = 24;

/** Loads node-pty lazily; the native binary may be missing on a host. */
export function loadNodePty(): PtyBackend {
  const require = createRequire(import.meta.url);
  // node-pty is CommonJS with a native addon; a missing build throws here.
  const mod: unknown = require('node-pty');
  // Invariant: node-pty ^1.1.0 exports spawn(file, args, options) as PtyBackend declares.
  return mod as PtyBackend;
}

function fail(
  code: 'InvalidArgument' | 'NotFound' | 'Unsupported' | 'Io' | 'PreconditionFailed',
  key: string,
  fallback: string,
  cause?: unknown,
  path?: string,
): AppError {
  return AppError.create({
    code,
    message: { key, fallback },
    ...(cause === undefined ? {} : { cause }),
    ...(path === undefined ? {} : { details: { path } }),
  });
}

function validSize(n: number): boolean {
  return Number.isInteger(n) && n >= 1 && n <= MAX_PTY_SIZE;
}

function errnoCode(e: unknown): string | undefined {
  if (typeof e === 'object' && e !== null && 'code' in e) {
    const c = e.code;
    return typeof c === 'string' ? c : undefined;
  }
  return undefined;
}

/** Options of {@link NodePty}. */
export interface NodePtyOptions {
  /** Test seam: replaces the lazily loaded node-pty module. */
  readonly backend?: PtyBackend | (() => PtyBackend);
  /** Test seam: directory check; defaults to `fs.statSync(...).isDirectory()`. */
  readonly isDirectory?: (path: string) => boolean;
  /** Test seam: executable-file check used for the POSIX program lookup. */
  readonly isExecutable?: (path: string) => boolean;
}

function isExecutableFile(path: string): boolean {
  try {
    if (!statSync(path).isFile()) return false;
    accessSync(path, constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

/**
 * POSIX only: forkpty reports a missing program as a child exit code, not an error, so look it
 * up first (absolute path, or a bare name on the shell's PATH). Windows leaves this to ConPTY.
 */
function programExists(
  exe: string,
  cwd: string,
  env: Readonly<Record<string, string>>,
  separator: string,
  check: (p: string) => boolean,
): boolean {
  // The child chdirs to `cwd` before exec, so relative paths resolve against it, not ours.
  if (isAbsolute(exe) || exe.includes('/')) return check(resolve(cwd, exe));
  return (env['PATH'] ?? '')
    .split(separator)
    .some((d) => d !== '' && check(resolve(cwd, join(d, exe))));
}

function liveIsDirectory(path: string): boolean {
  try {
    return statSync(path).isDirectory();
  } catch {
    return false;
  }
}

/** Pseudo-terminal sessions backed by node-pty (ConPTY on Windows). */
export class NodePty implements PtyPort {
  readonly #env: EnvPort;
  readonly #backend: PtyBackend | (() => PtyBackend);
  readonly #isDirectory: (path: string) => boolean;
  readonly #isExecutable: (path: string) => boolean;
  #loaded: PtyBackend | undefined;

  constructor(env: EnvPort, options: NodePtyOptions = {}) {
    this.#env = env;
    this.#backend = options.backend ?? loadNodePty;
    this.#isDirectory = options.isDirectory ?? liveIsDirectory;
    this.#isExecutable = options.isExecutable ?? isExecutableFile;
  }

  spawn(shell: ShellSpec, options: PtySpawnOptions, o?: CallOptions): Result<PtyHandle> {
    if (o?.signal?.aborted === true) return err(AppError.cancelled());
    const exe = shell.executable;
    if (exe === '' || exe.includes('\0')) {
      return err(fail('InvalidArgument', 'pty.shell.invalid', 'The shell executable is invalid.'));
    }
    const args = [...(shell.args ?? [])];
    if (args.some((a) => a.includes('\0'))) {
      return err(fail('InvalidArgument', 'pty.args.invalid', 'Shell arguments contain NUL.'));
    }
    const cols = options.cols ?? DEFAULT_COLS;
    const rows = options.rows ?? DEFAULT_ROWS;
    if (!validSize(cols) || !validSize(rows)) {
      return err(
        fail(
          'InvalidArgument',
          'pty.size.invalid',
          `The terminal size must be whole numbers from 1 to ${String(MAX_PTY_SIZE)}.`,
        ),
      );
    }
    if (options.cwd === '' || options.cwd.includes('\0')) {
      return err(fail('InvalidArgument', 'pty.cwd.invalid', 'The working directory is invalid.'));
    }
    if (!this.#isDirectory(options.cwd)) {
      return err(
        fail(
          'NotFound',
          'pty.cwd.missing',
          'The working directory does not exist.',
          undefined,
          options.cwd,
        ),
      );
    }
    const env = buildPtyEnv(this.#env, options.env);
    if (!env.ok) return env;

    if (
      this.#env.platform !== 'win32' &&
      !programExists(exe, options.cwd, env.value, this.#env.pathSeparator, this.#isExecutable)
    ) {
      return err(
        fail(
          'NotFound',
          'pty.shell.missing',
          'The shell executable was not found.',
          undefined,
          exe,
        ),
      );
    }

    let backend: PtyBackend;
    try {
      this.#loaded ??= typeof this.#backend === 'function' ? this.#backend() : this.#backend;
      backend = this.#loaded;
    } catch (cause) {
      return err(
        fail(
          'Unsupported',
          'pty.unavailable',
          'Terminals are not available on this system.',
          cause,
        ),
      );
    }

    let proc: PtyBackendProcess;
    try {
      proc = backend.spawn(exe, args, {
        name: 'xterm-256color',
        cols,
        rows,
        cwd: options.cwd,
        env: env.value,
        encoding: 'utf8',
      });
    } catch (cause) {
      const notFound =
        errnoCode(cause) === 'ENOENT' ||
        (cause instanceof Error &&
          /ENOENT|not found|No such file|File not found/i.test(cause.message));
      return err(
        notFound
          ? fail('NotFound', 'pty.shell.missing', 'The shell executable was not found.', cause, exe)
          : fail('Io', 'pty.spawn.failed', 'The terminal could not be started.', cause),
      );
    }
    const handle = new Session(proc, cols, rows, this.#env.platform !== 'win32');
    if (o?.signal !== undefined) {
      const sub = onAbort(o.signal, () => {
        handle.kill('SIGKILL');
      });
      void handle.exit.then(() => {
        sub.release();
      });
    }
    return ok(handle);
  }
}

class Session implements PtyHandle {
  readonly pid: number;
  cols: number;
  rows: number;
  readonly exit: Promise<PtyExit>;
  readonly #proc: PtyBackendProcess;
  readonly #dataListeners = new Set<(c: string) => void>();
  readonly #exitListeners = new Set<(e: PtyExit) => void>();
  readonly #signals: boolean;
  #exited: PtyExit | undefined;

  /** @param signals false on Windows, where node-pty throws for any explicit signal. */
  constructor(proc: PtyBackendProcess, cols: number, rows: number, signals: boolean) {
    this.#proc = proc;
    this.#signals = signals;
    this.pid = proc.pid;
    this.cols = cols;
    this.rows = rows;
    this.exit = new Promise<PtyExit>((resolve) => {
      proc.onExit((e) => {
        if (this.#exited !== undefined) return;
        const exit: PtyExit =
          e.signal === undefined || e.signal === 0
            ? { exitCode: e.exitCode }
            : { exitCode: e.exitCode, signal: e.signal };
        this.#exited = exit;
        resolve(exit);
        for (const l of [...this.#exitListeners])
          safely(() => {
            l(exit);
          });
        this.#exitListeners.clear();
        this.#dataListeners.clear();
      });
    });
    proc.onData((chunk) => {
      for (const l of [...this.#dataListeners])
        safely(() => {
          l(chunk);
        });
    });
  }

  onData(listener: (chunk: string) => void): Release {
    this.#dataListeners.add(listener);
    return {
      release: () => {
        this.#dataListeners.delete(listener);
      },
    };
  }

  onExit(listener: (exit: PtyExit) => void): Release {
    if (this.#exited !== undefined) {
      const e = this.#exited;
      let released = false;
      queueMicrotask(() => {
        if (!released)
          safely(() => {
            listener(e);
          });
      });
      return {
        release: () => {
          released = true;
        },
      };
    }
    this.#exitListeners.add(listener);
    return {
      release: () => {
        this.#exitListeners.delete(listener);
      },
    };
  }

  write(data: string): Result<void> {
    if (this.#exited !== undefined) return err(ended());
    try {
      this.#proc.write(data);
      return ok(undefined);
    } catch (cause) {
      return err(fail('Io', 'pty.write.failed', 'Writing to the terminal failed.', cause));
    }
  }

  resize(cols: number, rows: number): Result<void> {
    if (!validSize(cols) || !validSize(rows)) {
      return err(
        fail(
          'InvalidArgument',
          'pty.size.invalid',
          `The terminal size must be whole numbers from 1 to ${String(MAX_PTY_SIZE)}.`,
        ),
      );
    }
    if (this.#exited !== undefined) return err(ended());
    try {
      this.#proc.resize(cols, rows);
    } catch (cause) {
      return err(fail('Io', 'pty.resize.failed', 'Resizing the terminal failed.', cause));
    }
    this.cols = cols;
    this.rows = rows;
    return ok(undefined);
  }

  kill(signal?: 'SIGTERM' | 'SIGKILL' | 'SIGHUP' | 'SIGINT'): void {
    if (this.#exited !== undefined) return;
    try {
      // ConPTY has no signals: node-pty throws for any explicit one, so terminate plainly.
      if (this.#signals) this.#proc.kill(signal);
      else this.#proc.kill();
    } catch {
      // Already gone or not killable: kill is best effort and idempotent.
    }
  }
}

function ended(): AppError {
  return fail('PreconditionFailed', 'pty.ended', 'The terminal session has ended.');
}

function safely(f: () => void): void {
  try {
    f();
  } catch {
    // A faulty listener must not break the others or the pty stream.
  }
}
