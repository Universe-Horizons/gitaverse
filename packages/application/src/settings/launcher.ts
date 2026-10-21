/**
 * `ExternalLauncherPort`: starts external programs (diff/merge tools, editors, terminals, file
 * managers). The port is owned by this module; `SpawnerExternalLauncher` implements it over the
 * frozen `ProcessSpawnerPort`, so hosts need no new adapter.
 */
import { ok, type CallOptions, type Result } from '@git-averse/kernel';
import type { EnvPort, ProcessExit, ProcessSpawnerPort } from '@git-averse/ports';

/** A program to start: no shell, `args` are passed verbatim. */
export interface LaunchRequest {
  readonly executable: string;
  readonly args: readonly string[];
  readonly cwd?: string;
}

/** A started external program. */
export interface LaunchedTool {
  /** OS process id when known. */
  readonly pid?: number;
  /** Resolves when the program ends; never rejects. */
  readonly exit: Promise<ProcessExit>;
}

/** Starts external programs. */
export interface ExternalLauncherPort {
  /**
   * Starts `request` and returns without waiting for it to end.
   *
   * @returns Err `NotFound` when the program does not exist, `Io` for other start failures,
   * `Cancelled` when `o.signal` is already aborted. A later abort of `o.signal` terminates the
   * program.
   */
  launch(request: LaunchRequest, o?: CallOptions): Result<LaunchedTool>;
}

async function drain(stream: AsyncIterable<Uint8Array>): Promise<void> {
  try {
    const it = stream[Symbol.asyncIterator]();
    while (!(await it.next()).done) {
      // discard
    }
  } catch {
    // A broken pipe from a tool that exited early is not an error for a fire-and-forget launch.
  }
}

/** {@link ExternalLauncherPort} over a `ProcessSpawnerPort`; the child gets the host's environment. */
export class SpawnerExternalLauncher implements ExternalLauncherPort {
  readonly #spawner: ProcessSpawnerPort;
  readonly #env: EnvPort;

  constructor(spawner: ProcessSpawnerPort, env: EnvPort) {
    this.#spawner = spawner;
    this.#env = env;
  }

  launch(request: LaunchRequest, o?: CallOptions): Result<LaunchedTool> {
    const spawned = this.#spawner.spawn(
      {
        executable: request.executable,
        args: request.args,
        ...(request.cwd === undefined ? {} : { cwd: request.cwd }),
        env: this.#env.inherited,
        stdin: 'ignore',
        windowsHide: false,
      },
      o,
    );
    if (!spawned.ok) return spawned;
    const child = spawned.value;
    // The pipes must be consumed or a chatty tool would stall on back-pressure.
    void drain(child.stdout);
    void drain(child.stderr);
    return ok({ ...(child.pid === undefined ? {} : { pid: child.pid }), exit: child.exit });
  }
}
