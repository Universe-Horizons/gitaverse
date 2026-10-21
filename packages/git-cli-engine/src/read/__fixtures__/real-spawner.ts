/**
 * (Copy of git-cli-exec's test fixture; test packages cannot share it through a barrel.)
 * Test-only `ProcessSpawnerPort` over `node:child_process`, used by the integration tests.
 *
 * The production implementation is `NodeProcessSpawner` in `@git-averse/adapter-node`, but the
 * package graph (packages/tooling/package-graph.json) does not let git-cli-engine tests import
 * adapter-node. This mirrors its contract closely: no shell, the exact environment, executable
 * resolved on the child's own PATH, a process group per child on POSIX and `kill('tree')`
 * reaching grandchildren (SIGTERM, then SIGKILL), `taskkill /T /F` on Windows.
 */
import { spawn, type ChildProcess } from 'node:child_process';
import { accessSync, constants, statSync } from 'node:fs';
import { delimiter, isAbsolute, join } from 'node:path';

import {
  AppError,
  deferred,
  err,
  ok,
  onAbort,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';
import type {
  ChildProcessHandle,
  KillMode,
  ProcessExit,
  ProcessSpawnerPort,
  ProcessSpec,
} from '@git-averse/ports';

function resolveOnPath(
  executable: string,
  env: Readonly<Record<string, string>>,
): string | undefined {
  const exists = (p: string): boolean => {
    try {
      if (!statSync(p).isFile()) return false;
      if (process.platform !== 'win32') accessSync(p, constants.X_OK);
      return true;
    } catch {
      return false;
    }
  };
  if (isAbsolute(executable) || executable.includes('/'))
    return exists(executable) ? executable : undefined;
  const path = env['PATH'] ?? env['Path'] ?? '';
  for (const dir of path.split(delimiter)) {
    if (dir === '' || !isAbsolute(dir)) continue;
    for (const ext of process.platform === 'win32' ? ['.exe', ''] : ['']) {
      const candidate = join(dir, executable + ext);
      if (exists(candidate)) return candidate;
    }
  }
  return undefined;
}

class Pipe implements AsyncIterable<Uint8Array> {
  readonly #stream: NodeJS.ReadableStream;
  constructor(stream: NodeJS.ReadableStream) {
    this.#stream = stream;
  }
  async *[Symbol.asyncIterator](): AsyncIterator<Uint8Array> {
    for await (const chunk of this.#stream) {
      // Node yields Buffers (a Uint8Array subclass) for binary pipes.
      yield chunk as Uint8Array;
    }
  }
}

class Handle implements ChildProcessHandle {
  readonly pid: number;
  readonly stdout: AsyncIterable<Uint8Array>;
  readonly stderr: AsyncIterable<Uint8Array>;
  readonly exit: Promise<ProcessExit>;
  readonly #child: ChildProcess;
  #exited = false;
  #treeKilled = false;

  constructor(child: ChildProcess, pid: number) {
    this.#child = child;
    this.pid = pid;
    if (child.stdout === null || child.stderr === null) throw new Error('pipes missing');
    this.stdout = new Pipe(child.stdout);
    this.stderr = new Pipe(child.stderr);
    child.stdin?.on('error', () => undefined);
    const exit = deferred<ProcessExit>();
    child.once('exit', (code, signal) => {
      this.#exited = true;
      exit.resolve({ code, signal });
    });
    this.exit = exit.promise;
  }

  writeStdin(data: Uint8Array): Promise<void> {
    const stdin = this.#child.stdin;
    if (!stdin?.writable) return Promise.resolve();
    return new Promise((resolve) => {
      stdin.write(data, () => {
        resolve();
      });
    });
  }

  closeStdin(): void {
    this.#child.stdin?.end();
  }

  kill(mode: KillMode): void {
    if (mode === 'graceful') {
      if (!this.#exited) this.#child.kill('SIGTERM');
      return;
    }
    if (this.#treeKilled) return;
    this.#treeKilled = true;
    if (process.platform === 'win32') {
      spawn('taskkill', ['/PID', String(this.pid), '/T', '/F'], {
        stdio: 'ignore',
        windowsHide: true,
      }).on('error', () => this.#child.kill());
      return;
    }
    try {
      process.kill(-this.pid, 'SIGTERM');
      setTimeout(() => {
        try {
          process.kill(-this.pid, 'SIGKILL');
        } catch {
          // group already gone
        }
      }, 500).unref();
    } catch {
      this.#child.kill('SIGKILL');
    }
  }
}

/** Real process spawner for integration tests (see the module comment). */
export class RealProcessSpawner implements ProcessSpawnerPort {
  /** Every spawned argv, for assertions. */
  readonly spawned: (readonly string[])[] = [];

  spawn(spec: ProcessSpec, o?: CallOptions): Result<ChildProcessHandle> {
    if (o?.signal?.aborted === true) return err(AppError.cancelled());
    const resolved = resolveOnPath(spec.executable, spec.env);
    if (resolved === undefined) {
      return err(
        AppError.create({
          code: 'NotFound',
          message: { key: 'test.spawn.notFound', fallback: 'not found' },
          details: { path: spec.executable },
        }),
      );
    }
    const child = spawn(resolved, [...spec.args], {
      cwd: spec.cwd,
      env: { ...spec.env },
      shell: false,
      windowsHide: true,
      detached: process.platform !== 'win32',
      stdio: [spec.stdin === 'ignore' ? 'ignore' : 'pipe', 'pipe', 'pipe'],
    });
    child.on('error', () => undefined);
    if (child.pid === undefined) {
      return err(
        AppError.create({
          code: 'Io',
          message: { key: 'test.spawn.failed', fallback: 'spawn failed' },
        }),
      );
    }
    this.spawned.push(spec.args);
    const handle = new Handle(child, child.pid);
    if (spec.stdin instanceof Uint8Array) {
      void handle.writeStdin(spec.stdin).then(() => {
        handle.closeStdin();
      });
    }
    if (o?.signal !== undefined) {
      const stop = onAbort(o.signal, () => {
        handle.kill('tree');
      });
      void handle.exit.then(() => {
        stop.release();
      });
    }
    if (o?.timeoutMs !== undefined) {
      const t = setTimeout(() => {
        handle.kill('tree');
      }, o.timeoutMs);
      void handle.exit.then(() => {
        clearTimeout(t);
      });
    }
    return ok(handle);
  }
}
