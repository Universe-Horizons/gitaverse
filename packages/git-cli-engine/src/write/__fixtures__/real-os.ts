/**
 * Test-only real OS ports for the write engine's integration tests. The production adapters live
 * in `@git-averse/adapter-node`, which git-cli-engine tests may not import
 * (packages/tooling/package-graph.json); these mirror their contracts closely enough for git:
 * no shell, the exact environment, a process group per child (tree kill), and a
 * `FileSystemPort` over `node:fs/promises` with ENOENT → NotFound.
 */
import { spawn, type ChildProcess } from 'node:child_process';
import { accessSync, constants, statSync } from 'node:fs';
import {
  lstat,
  mkdir,
  readFile,
  readdir,
  realpath,
  rename,
  rm,
  stat,
  writeFile,
} from 'node:fs/promises';
import { delimiter, dirname, isAbsolute, join } from 'node:path';
import { performance } from 'node:perf_hooks';

import {
  AppError,
  deferred,
  err,
  ok,
  onAbort,
  type AsyncResult,
  type CallOptions,
  type Release,
  type Result,
} from '@git-averse/kernel';
import type {
  ChildProcessHandle,
  ClockPort,
  DirEntry,
  EnvPort,
  FileKind,
  FileStat,
  FileSystemPort,
  KillMode,
  Platform,
  ProcessExit,
  ProcessSpawnerPort,
  ProcessSpec,
} from '@git-averse/ports';

export class RealClock implements ClockPort {
  now(): number {
    return Date.now();
  }
  monotonic(): number {
    return performance.now();
  }
  setTimeout(fn: () => void, ms: number): Release {
    const t = setTimeout(fn, ms);
    return {
      release: () => {
        clearTimeout(t);
      },
    };
  }
  setInterval(fn: () => void, ms: number): Release {
    const t = setInterval(fn, ms);
    return {
      release: () => {
        clearInterval(t);
      },
    };
  }
}

export const hostPlatform: Platform =
  process.platform === 'win32' || process.platform === 'darwin' ? process.platform : 'linux';

export function realEnv(vars: Readonly<Record<string, string>>): EnvPort {
  return {
    platform: hostPlatform,
    cpuCount: 4,
    get: (name) => {
      if (hostPlatform !== 'win32') return vars[name];
      const k = Object.keys(vars).find((x) => x.toUpperCase() === name.toUpperCase());
      return k === undefined ? undefined : vars[k];
    },
    homeDir: vars['HOME'] ?? '',
    appDataDir: '',
    tmpDir: '',
    pathSeparator: delimiter === ';' ? ';' : ':',
    inherited: vars,
  };
}

function fsError(e: unknown, path: string): AppError {
  // Node's fs errors carry a string `code`.
  const code = (e as { code?: string }).code;
  return AppError.create({
    code: code === 'ENOENT' || code === 'ENOTDIR' ? 'NotFound' : 'Io',
    message: { key: 'test.fs.error', fallback: 'fs error {code}', params: { code: String(code) } },
    details: { path },
  });
}

async function attempt<T>(path: string, f: () => Promise<T>): AsyncResult<T> {
  try {
    return ok(await f());
  } catch (e: unknown) {
    return err(fsError(e, path));
  }
}

function kindOf(s: {
  isFile(): boolean;
  isDirectory(): boolean;
  isSymbolicLink(): boolean;
}): FileKind {
  if (s.isSymbolicLink()) return 'symlink';
  if (s.isFile()) return 'file';
  if (s.isDirectory()) return 'directory';
  return 'other';
}

/** A complete `FileSystemPort` over `node:fs/promises`. */
export class RealFileSystem implements FileSystemPort {
  readFile(path: string): AsyncResult<Uint8Array> {
    return attempt(path, async () => new Uint8Array(await readFile(path)));
  }
  readText(path: string): AsyncResult<string> {
    return attempt(path, async () => (await readFile(path, 'utf8')).replace(/^\uFEFF/, ''));
  }
  writeFileAtomic(path: string, data: Uint8Array | string): AsyncResult<void> {
    return attempt(path, async () => {
      const tmp = join(dirname(path), `.tmp-${String(process.pid)}-${String(Date.now())}`);
      await writeFile(tmp, data);
      await rename(tmp, path);
    });
  }
  async stat(path: string): AsyncResult<FileStat | null> {
    try {
      const s = await stat(path);
      // Like adapter-node: Windows has no permission bits, so `mode` is 0 there.
      return ok({
        kind: kindOf(s),
        size: s.size,
        mtimeMs: s.mtimeMs,
        mode: hostPlatform === 'win32' ? 0 : s.mode & 0o777,
      });
    } catch (e: unknown) {
      const code = (e as { code?: string }).code;
      return code === 'ENOENT' || code === 'ENOTDIR' ? ok(null) : err(fsError(e, path));
    }
  }
  readDir(path: string): AsyncResult<readonly DirEntry[]> {
    return attempt(path, async () =>
      (await readdir(path, { withFileTypes: true })).map((d) => ({
        name: d.name,
        kind: kindOf(d),
      })),
    );
  }
  mkdirp(path: string): AsyncResult<void> {
    return attempt(path, async () => {
      await mkdir(path, { recursive: true });
    });
  }
  remove(path: string, opts: { readonly recursive: boolean }): AsyncResult<void> {
    return attempt(path, () => rm(path, { recursive: opts.recursive, force: true }));
  }
  realpath(path: string): AsyncResult<string> {
    return attempt(path, () => realpath(path));
  }
  rename(from: string, to: string): AsyncResult<void> {
    return attempt(from, () => rename(from, to));
  }
  async exists(path: string): Promise<boolean> {
    try {
      await lstat(path);
      return true;
    } catch {
      return false;
    }
  }
}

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
    if (this.#exited) return;
    if (mode === 'graceful' || process.platform === 'win32') {
      this.#child.kill(mode === 'graceful' ? 'SIGTERM' : 'SIGKILL');
      return;
    }
    try {
      process.kill(-this.pid, 'SIGKILL');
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
        AppError.create({ code: 'Io', message: { key: 'test.spawn', fallback: 'spawn failed' } }),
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
    return ok(handle);
  }
}
