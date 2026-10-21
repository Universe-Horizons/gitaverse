/**
 * Minimal real {@link ProcessSpawnerPort} for integration tests. `adapter-credentials` may not depend on
 * `adapter-node`, so tests use this thin `child_process` wrapper instead.
 */
import { spawn as nodeSpawn } from 'node:child_process';

import { AppError, err, ok, type CallOptions, type Result } from '@git-averse/kernel';
import type {
  ChildProcessHandle,
  KillMode,
  ProcessExit,
  ProcessSpawnerPort,
  ProcessSpec,
} from '@git-averse/ports';

export class RealSpawner implements ProcessSpawnerPort {
  spawn(spec: ProcessSpec, o?: CallOptions): Result<ChildProcessHandle> {
    if (o?.signal?.aborted === true) return err(AppError.cancelled());
    const child = nodeSpawn(spec.executable, [...spec.args], {
      env: { ...spec.env },
      ...(spec.cwd === undefined ? {} : { cwd: spec.cwd }),
      stdio: ['pipe', 'pipe', 'pipe'],
      windowsHide: true,
    });
    // An error event (ENOENT) is handled below through `pid === undefined`.
    child.on('error', () => undefined);
    const exit = new Promise<ProcessExit>((resolve) => {
      child.once('close', (code, signal) => {
        resolve({ code, signal });
      });
    });
    const handle: ChildProcessHandle = {
      ...(child.pid === undefined ? {} : { pid: child.pid }),
      stdout: child.stdout,
      stderr: child.stderr,
      exit,
      writeStdin: (data) =>
        new Promise((resolve) => {
          child.stdin.write(data, () => {
            resolve();
          });
        }),
      closeStdin: () => {
        child.stdin.end();
      },
      kill: (mode: KillMode) => {
        child.kill(mode === 'tree' ? 'SIGKILL' : 'SIGTERM');
      },
    };
    // A failed spawn has no pid; the port wants a synchronous NotFound.
    if (child.pid === undefined) {
      child.stdin.on('error', () => undefined);
      return err(
        AppError.create({
          code: 'NotFound',
          message: { key: 'error.process.notFound', fallback: 'Executable not found.' },
          details: { path: spec.executable },
        }),
      );
    }
    child.stdin.on('error', () => undefined);
    if (spec.stdin === 'ignore') child.stdin.end();
    else if (spec.stdin !== undefined) child.stdin.end(spec.stdin);
    o?.signal?.addEventListener('abort', () => {
      child.kill('SIGKILL');
    });
    return ok(handle);
  }
}
