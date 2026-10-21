/** `ProcessSpawnerPort` on `node:child_process`. */
import { spawn as nodeSpawn, type ChildProcess } from 'node:child_process';
import { statSync } from 'node:fs';

import {
  AppError,
  deferred,
  err,
  invariant,
  ok,
  onAbort,
  type CallOptions,
  type Release,
  type Result,
} from '@git-averse/kernel';
import type {
  ChildProcessHandle,
  KillMode,
  Platform,
  ProcessExit,
  ProcessSpawnerPort,
  ProcessSpec,
} from '@git-averse/ports';

import { unrefTimers } from '../internal/call-scope.js';
import { errnoCode } from '../internal/node-errors.js';

import { PipeIterable } from './pipe-iterable.js';
import { liveProbe, resolveExecutable, type ExecutableProbe } from './resolve-executable.js';

/** Options of {@link NodeProcessSpawner}. */
export interface NodeProcessSpawnerOptions {
  /** Bytes buffered per output stream before the pipe is paused (default 1 MiB). */
  readonly highWaterMark?: number;
  /**
   * After a `'tree'` kill on POSIX, the process group gets SIGTERM first and SIGKILL after this
   * many milliseconds (default 2000), so git can remove its lock files.
   */
  readonly killGraceMs?: number;
  /** Test seam: the platform whose kill and lookup rules apply. */
  readonly platform?: Platform;
  /** Test seam: executable probing. */
  readonly probe?: ExecutableProbe;
}

const defaultHighWaterMark = 1024 * 1024;
const defaultKillGraceMs = 2000;

function hasNul(s: string): boolean {
  return s.includes('\0');
}

function invalidSpec(fallback: string): AppError {
  return AppError.create({
    code: 'InvalidArgument',
    message: { key: 'error.process.invalidSpec', fallback },
  });
}

function notFound(executable: string, what: 'executable' | 'cwd', path: string): AppError {
  return AppError.create({
    code: 'NotFound',
    message:
      what === 'executable'
        ? {
            key: 'error.process.executableNotFound',
            fallback: 'Program not found: {executable}',
            params: { executable },
          }
        : {
            key: 'error.process.cwdNotFound',
            fallback: 'Working directory not found: {path}',
            params: { path },
          },
    details: { path, executable },
  });
}

function spawnFailed(executable: string, cause: unknown): AppError {
  const errno = errnoCode(cause) ?? 'unknown';
  return AppError.create({
    code: 'Io',
    message: {
      key: 'error.process.spawnFailed',
      fallback: 'Could not start {executable} ({errno}).',
      params: { executable, errno },
    },
    retryable: errno === 'EAGAIN' || errno === 'EMFILE' || errno === 'ENFILE',
    details: { executable, errno },
    cause,
  });
}

function isDirectory(path: string): boolean {
  try {
    return statSync(path).isDirectory();
  } catch {
    return false;
  }
}

/**
 * Starts child processes without a shell.
 *
 * - The executable is resolved on the `PATH` of `spec.env` (never the parent's), the environment
 *   is exactly `spec.env`, arguments are passed verbatim.
 * - `windowsHide` defaults to true. On POSIX every child leads its own process group so that
 *   `kill('tree')` reaches grandchildren (SIGTERM, then SIGKILL after `killGraceMs`); on Windows
 *   `taskkill /T /F` kills the tree.
 * - stdout and stderr are back-pressured {@link PipeIterable}s.
 * - `o.signal` (and `o.timeoutMs`) kill the tree; `exit` still resolves.
 */
export class NodeProcessSpawner implements ProcessSpawnerPort {
  readonly #highWaterMark: number;
  readonly #killGraceMs: number;
  readonly #platform: Platform;
  readonly #probe: ExecutableProbe;

  constructor(opts: NodeProcessSpawnerOptions = {}) {
    this.#highWaterMark = opts.highWaterMark ?? defaultHighWaterMark;
    this.#killGraceMs = opts.killGraceMs ?? defaultKillGraceMs;
    const p = opts.platform ?? process.platform;
    this.#platform = p === 'win32' || p === 'darwin' ? p : 'linux';
    this.#probe = opts.probe ?? liveProbe;
  }

  /**
   * @returns Err with `Cancelled` when `o.signal` already aborted, `InvalidArgument` for NUL
   * bytes in the spec, `NotFound` when the executable or `cwd` does not exist, `Io` when the
   * OS refuses to start the process.
   */
  spawn(spec: ProcessSpec, o?: CallOptions): Result<ChildProcessHandle> {
    if (o?.signal?.aborted === true) return err(AppError.cancelled());
    if (
      hasNul(spec.executable) ||
      spec.args.some(hasNul) ||
      Object.entries(spec.env).some(([k, v]) => hasNul(k) || hasNul(v) || k.includes('=')) ||
      (spec.cwd !== undefined && hasNul(spec.cwd))
    ) {
      return err(invalidSpec('Process arguments and environment must not contain NUL bytes.'));
    }
    const cwd = spec.cwd ?? process.cwd();
    if (!isDirectory(cwd)) return err(notFound(spec.executable, 'cwd', cwd));
    const resolved = resolveExecutable(spec.executable, spec.env, cwd, this.#platform, this.#probe);
    if (resolved === undefined)
      return err(notFound(spec.executable, 'executable', spec.executable));

    let child: ChildProcess;
    try {
      child = nodeSpawn(resolved, [...spec.args], {
        cwd,
        env: { ...spec.env },
        shell: false,
        windowsHide: spec.windowsHide ?? true,
        windowsVerbatimArguments: false,
        detached: this.#platform !== 'win32',
        stdio: [spec.stdin === 'ignore' ? 'ignore' : 'pipe', 'pipe', 'pipe'],
      });
    } catch (e: unknown) {
      return err(spawnFailed(spec.executable, e));
    }
    // Late 'error' events (a failed kill, a spawn failure) must not crash the process; the
    // outcome is observed through the missing pid below or through `exit`.
    child.on('error', () => undefined);
    if (child.pid === undefined) {
      // Node reports spawn failures asynchronously, but a missing pid already tells us.
      return err(spawnFailed(spec.executable, undefined));
    }
    const handle = new NodeChildProcessHandle(child, child.pid, {
      highWaterMark: this.#highWaterMark,
      killGraceMs: this.#killGraceMs,
      platform: this.#platform,
    });
    if (spec.stdin instanceof Uint8Array) {
      void handle.writeStdin(spec.stdin).then(() => {
        handle.closeStdin();
      });
    }
    handle.bindCancellation(o);
    return ok(handle);
  }
}

interface HandleOptions {
  readonly highWaterMark: number;
  readonly killGraceMs: number;
  readonly platform: Platform;
}

/** The handle of one running child. */
export class NodeChildProcessHandle implements ChildProcessHandle {
  readonly pid: number;
  readonly stdout: PipeIterable;
  readonly stderr: PipeIterable;
  readonly exit: Promise<ProcessExit>;
  readonly #child: ChildProcess;
  readonly #opts: HandleOptions;
  #exited = false;
  #treeKilled = false;
  #stdinClosed = false;
  readonly #releases: Release[] = [];

  constructor(child: ChildProcess, pid: number, opts: HandleOptions) {
    this.#child = child;
    this.pid = pid;
    this.#opts = opts;
    // stdout/stderr are always 'pipe' (see spawn), so the streams exist.
    const { stdout, stderr } = child;
    invariant(stdout !== null && stderr !== null, 'child stdio pipes missing');
    this.stdout = new PipeIterable(stdout, opts.highWaterMark);
    this.stderr = new PipeIterable(stderr, opts.highWaterMark);
    // EPIPE when the child exits before reading its input is expected; writeStdin resolves.
    child.stdin?.on('error', () => undefined);
    const exit = deferred<ProcessExit>();
    child.once('exit', (code, signal) => {
      this.#exited = true;
      for (const r of this.#releases.splice(0)) r.release();
      exit.resolve({ code, signal });
    });
    this.exit = exit.promise;
  }

  /** Kills the tree when `o.signal` aborts or `o.timeoutMs` elapses. */
  bindCancellation(o: CallOptions | undefined): void {
    if (o?.signal !== undefined) {
      this.#releases.push(
        onAbort(o.signal, () => {
          this.kill('tree');
        }),
      );
    }
    if (o?.timeoutMs !== undefined) {
      this.#releases.push(
        unrefTimers.setTimeout(() => {
          this.kill('tree');
        }, o.timeoutMs),
      );
    }
  }

  /** Resolves once `data` is handed to the OS, or immediately when stdin is closed. */
  writeStdin(data: Uint8Array): Promise<void> {
    const stdin = this.#child.stdin;
    if (stdin === null || this.#stdinClosed || stdin.destroyed || !stdin.writable) {
      return Promise.resolve();
    }
    return new Promise((resolve) => {
      stdin.write(data, () => {
        resolve();
      });
    });
  }

  /** Ends stdin; idempotent. */
  closeStdin(): void {
    if (this.#stdinClosed) return;
    this.#stdinClosed = true;
    this.#child.stdin?.end();
  }

  /** `'graceful'`: SIGTERM to the child. `'tree'`: the whole process tree. Never throws. */
  kill(mode: KillMode): void {
    if (mode === 'graceful') {
      if (!this.#exited) this.#child.kill('SIGTERM');
      return;
    }
    if (this.#treeKilled) return;
    this.#treeKilled = true;
    if (this.#opts.platform === 'win32') {
      if (this.#exited) return;
      try {
        const killer = nodeSpawn('taskkill', ['/PID', String(this.pid), '/T', '/F'], {
          windowsHide: true,
          stdio: 'ignore',
        });
        killer.once('error', () => {
          this.#child.kill();
        });
      } catch {
        this.#child.kill();
      }
      return;
    }
    // The group outlives its leader while grandchildren run, so it is signalled even after the
    // direct child exited; ESRCH means the group is already gone.
    if (!signalGroup(this.pid, 'SIGTERM')) {
      if (!this.#exited) this.#child.kill('SIGKILL');
      return;
    }
    unrefTimers.setTimeout(() => {
      signalGroup(this.pid, 'SIGKILL');
    }, this.#opts.killGraceMs);
  }
}

function signalGroup(pid: number, signal: NodeJS.Signals): boolean {
  try {
    process.kill(-pid, signal);
    return true;
  } catch {
    return false;
  }
}
