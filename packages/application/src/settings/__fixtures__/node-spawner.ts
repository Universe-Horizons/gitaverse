/**
 * A minimal real `ProcessSpawnerPort` over `node:child_process` for the integration tests of
 * this module (`adapter-node` is not an allowed dependency of `application`'s tests).
 * It never uses a shell.
 */
import { spawn } from 'node:child_process';

import { AppError, err, ok, type CallOptions, type Result } from '@git-averse/kernel';
import type {
  ChildProcessHandle,
  ProcessExit,
  ProcessSpawnerPort,
  ProcessSpec,
} from '@git-averse/ports';

export class NodeTestSpawner implements ProcessSpawnerPort {
  readonly specs: ProcessSpec[] = [];

  spawn(spec: ProcessSpec, o?: CallOptions): Result<ChildProcessHandle> {
    this.specs.push(spec);
    if (o?.signal?.aborted === true) return err(AppError.cancelled());
    const child = spawn(spec.executable, [...spec.args], {
      cwd: spec.cwd,
      env: { ...spec.env },
      shell: false,
      stdio: [spec.stdin === 'ignore' ? 'ignore' : 'pipe', 'pipe', 'pipe'],
      windowsHide: spec.windowsHide ?? false,
    });
    const exit = new Promise<ProcessExit>((resolve) => {
      child.once('error', () => {
        resolve({ code: null, signal: 'ERROR' });
      });
      child.once('close', (code, signal) => {
        resolve({ code, signal });
      });
    });
    const failed = new Promise<NodeJS.ErrnoException>((resolve) => {
      child.once('error', resolve);
    });
    const kill = (): void => {
      child.kill('SIGKILL');
    };
    o?.signal?.addEventListener('abort', kill, { once: true });
    if (child.pid === undefined) {
      // spawn failed asynchronously (ENOENT): report it synchronously like the real adapter.
      void failed;
      return err(
        AppError.create({
          code: 'NotFound',
          message: { key: 'test.spawn', fallback: 'executable not found' },
        }),
      );
    }
    return ok({
      pid: child.pid,
      // stdio was requested as 'pipe', so both streams exist.
      stdout: child.stdout as AsyncIterable<Uint8Array>,
      stderr: child.stderr as AsyncIterable<Uint8Array>,
      exit,
      writeStdin: () => Promise.resolve(),
      closeStdin: () => undefined,
      kill,
    });
  }
}
