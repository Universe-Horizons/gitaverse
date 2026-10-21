/** The child-process handle shared by both fake spawners. */
import { deferred, onAbort, type Deferred, type Release } from '@git-averse/kernel';
import type { ChildProcessHandle, KillMode, ProcessExit, ProcessSpec } from '@git-averse/ports';

import { ByteChannel } from '../internal/byte-channel.js';
import { concatBytes } from '../internal/bytes.js';

/** Signal a fake reports for each kill mode (what Node reports on POSIX). */
export const killSignals: Readonly<Record<KillMode, string>> = {
  graceful: 'SIGTERM',
  tree: 'SIGKILL',
};

/**
 * A fake child: two byte channels, captured stdin and an exit promise. Exiting closes stdout,
 * stderr and stdin; a kill is recorded and, when `exitOnKill`, ends the process with the
 * kill's signal.
 */
export class FakeChild implements ChildProcessHandle {
  readonly pid: number;
  readonly spec: ProcessSpec;
  readonly stdoutChannel = new ByteChannel();
  readonly stderrChannel = new ByteChannel();
  readonly #exit: Deferred<ProcessExit> = deferred<ProcessExit>();
  readonly #killed: Deferred<KillMode> = deferred<KillMode>();
  readonly #stdinClosedSignal: Deferred<undefined> = deferred<undefined>();
  readonly #stdin: Uint8Array[] = [];
  #stdinClosed: boolean;
  #exited: ProcessExit | undefined;
  #killMode: KillMode | undefined;
  #abortHandle: Release | undefined;
  readonly #exitOnKill: boolean;

  constructor(
    pid: number,
    spec: ProcessSpec,
    signal: AbortSignal | undefined,
    exitOnKill: boolean,
  ) {
    this.pid = pid;
    this.spec = spec;
    this.#exitOnKill = exitOnKill;
    const initial = spec.stdin;
    this.#stdinClosed = initial !== undefined;
    if (this.#stdinClosed) this.#stdinClosedSignal.resolve(undefined);
    if (initial !== undefined && initial !== 'ignore') this.#stdin.push(initial.slice());
    // Port contract: an aborted signal kills the child ('tree'); the caller still observes exit.
    if (signal !== undefined) {
      this.#abortHandle = onAbort(signal, () => {
        this.kill('tree');
      });
    }
  }

  get stdout(): AsyncIterable<Uint8Array> {
    return this.stdoutChannel;
  }

  get stderr(): AsyncIterable<Uint8Array> {
    return this.stderrChannel;
  }

  get exit(): Promise<ProcessExit> {
    return this.#exit.promise;
  }

  /** Resolves with the mode of the first kill request. */
  get killed(): Promise<KillMode> {
    return this.#killed.promise;
  }

  /** The first kill mode requested, or `undefined`. */
  get killMode(): KillMode | undefined {
    return this.#killMode;
  }

  /** Everything written to stdin so far (spec bytes plus `writeStdin` data). */
  get stdinBytes(): Uint8Array {
    return concatBytes(this.#stdin);
  }

  get stdinClosed(): boolean {
    return this.#stdinClosed;
  }

  /** Resolves once stdin is closed (explicitly, by a spec with stdin bytes, or by exiting). */
  get whenStdinClosed(): Promise<undefined> {
    return this.#stdinClosedSignal.promise;
  }

  /** The exit status once the process ended. */
  get exited(): ProcessExit | undefined {
    return this.#exited;
  }

  writeStdin(data: Uint8Array): Promise<void> {
    // Like a closed pipe: writes after close (or after exit) are dropped and still resolve.
    if (!this.#stdinClosed && this.#exited === undefined) this.#stdin.push(data.slice());
    return Promise.resolve();
  }

  closeStdin(): void {
    this.#stdinClosed = true;
    this.#stdinClosedSignal.resolve(undefined);
  }

  /** Records the first kill; a kill after the process ended is ignored, as with a real process. */
  kill(mode: KillMode): void {
    if (this.#exited !== undefined) return;
    if (this.#killMode === undefined) {
      this.#killMode = mode;
      this.#killed.resolve(mode);
    }
    if (this.#exitOnKill) this.finish({ code: null, signal: killSignals[mode] });
  }

  /** Ends the process: closes the pipes and settles `exit`. Later calls are ignored. */
  finish(status: ProcessExit): void {
    if (this.#exited !== undefined) return;
    this.#exited = status;
    this.closeStdin();
    this.stdoutChannel.end();
    this.stderrChannel.end();
    this.#abortHandle?.release();
    this.#abortHandle = undefined;
    this.#exit.resolve(status);
  }
}
