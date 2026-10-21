/** {@link ProcessSpawnerPort} whose processes a test drives by hand (races, cancellation). */
import { deferred, ok, type CallOptions, type Deferred, type Result } from '@git-averse/kernel';
import type {
  ChildProcessHandle,
  KillMode,
  ProcessExit,
  ProcessSpawnerPort,
  ProcessSpec,
} from '@git-averse/ports';

import { toBytes } from '../internal/bytes.js';
import { abortedErr, toAppError, type ErrorLike } from '../internal/errors.js';

import { FakeChild } from './fake-child.js';

/** A spawned process under manual control. */
export interface ControllableProcess {
  readonly spec: ProcessSpec;
  readonly pid: number;
  /** Delivers stdout bytes (a string is UTF-8 encoded). Ignored after the process ended. */
  emitStdout(b: Uint8Array | string): void;
  /** Delivers stderr bytes (a string is UTF-8 encoded). Ignored after the process ended. */
  emitStderr(b: Uint8Array | string): void;
  /** Closes stdout and stderr without exiting (output ends before the exit status arrives). */
  endOutput(): void;
  /** Exits with `code`, closing every pipe. Only the first exit/exitWithSignal counts. */
  exit(code: number): void;
  /** Exits by a signal (`code` is `null`). */
  exitWithSignal(signal: string): void;
  /** Resolves with the first kill request's mode (an aborted spawn signal counts as `'tree'`). */
  readonly killed: Promise<KillMode>;
  /** The first kill mode requested, or `undefined` while not killed. */
  readonly killMode: KillMode | undefined;
  /** Everything written to stdin so far. */
  readonly stdin: Uint8Array;
  readonly stdinClosed: boolean;
  /** Exit status once ended. */
  readonly exited: ProcessExit | undefined;
  /** The handle the code under test received. */
  readonly handle: ChildProcessHandle;
}

/** Options of {@link ControllableProcessSpawner}. */
export interface ControllableProcessSpawnerOptions {
  /** Exit automatically (with the kill's signal) when killed. Default false: the test exits. */
  readonly exitOnKill?: boolean;
}

class Controllable implements ControllableProcess {
  readonly #child: FakeChild;

  constructor(child: FakeChild) {
    this.#child = child;
  }

  get spec(): ProcessSpec {
    return this.#child.spec;
  }

  get pid(): number {
    return this.#child.pid;
  }

  get handle(): ChildProcessHandle {
    return this.#child;
  }

  emitStdout(b: Uint8Array | string): void {
    this.#child.stdoutChannel.push(toBytes(b));
  }

  emitStderr(b: Uint8Array | string): void {
    this.#child.stderrChannel.push(toBytes(b));
  }

  endOutput(): void {
    this.#child.stdoutChannel.end();
    this.#child.stderrChannel.end();
  }

  exit(code: number): void {
    this.#child.finish({ code, signal: null });
  }

  exitWithSignal(signal: string): void {
    this.#child.finish({ code: null, signal });
  }

  get killed(): Promise<KillMode> {
    return this.#child.killed;
  }

  get killMode(): KillMode | undefined {
    return this.#child.killMode;
  }

  get stdin(): Uint8Array {
    return this.#child.stdinBytes;
  }

  get stdinClosed(): boolean {
    return this.#child.stdinClosed;
  }

  get exited(): ProcessExit | undefined {
    return this.#child.exited;
  }
}

/**
 * Every spawn succeeds and yields a {@link ControllableProcess}; nothing happens until the test
 * emits output and exits it. `next()` hands out processes in spawn order, waiting for the next
 * spawn when none is pending.
 */
export class ControllableProcessSpawner implements ProcessSpawnerPort {
  readonly #processes: ControllableProcess[] = [];
  readonly #unclaimed: ControllableProcess[] = [];
  readonly #waiters: Deferred<ControllableProcess>[] = [];
  readonly #exitOnKill: boolean;
  readonly #failures: { readonly error: ErrorLike }[] = [];
  #pid = 2000;

  constructor(opts: ControllableProcessSpawnerOptions = {}) {
    this.#exitOnKill = opts.exitOnKill === true;
  }

  /** Every process spawned so far, in spawn order. */
  get processes(): readonly ControllableProcess[] {
    return this.#processes;
  }

  /** Processes that have not exited. */
  get running(): readonly ControllableProcess[] {
    return this.#processes.filter((p) => p.exited === undefined);
  }

  /** The next process not yet returned by `next()`, waiting for a spawn if needed. */
  next(): Promise<ControllableProcess> {
    const p = this.#unclaimed.shift();
    if (p !== undefined) return Promise.resolve(p);
    const w = deferred<ControllableProcess>();
    this.#waiters.push(w);
    return w.promise;
  }

  /** Makes the next spawn fail with `error` (e.g. `NotFound`). */
  failNextSpawn(error: ErrorLike): void {
    this.#failures.push({ error });
  }

  spawn(spec: ProcessSpec, o?: CallOptions): Result<ChildProcessHandle> {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return aborted;
    const failure = this.#failures.shift();
    if (failure !== undefined) return { ok: false, error: toAppError(failure.error, 'spawn') };
    const child = new FakeChild(this.#pid++, spec, o?.signal, this.#exitOnKill);
    const p = new Controllable(child);
    this.#processes.push(p);
    const w = this.#waiters.shift();
    if (w !== undefined) w.resolve(p);
    else this.#unclaimed.push(p);
    return ok(child);
  }
}
