/** Scripted {@link ProcessSpawnerPort}: canned output per argv pattern, every spawn recorded. */
import {
  ok,
  type AppError,
  type CallOptions,
  type Result,
  type TimerSource,
} from '@git-averse/kernel';
import type {
  ChildProcessHandle,
  KillMode,
  ProcessExit,
  ProcessSpawnerPort,
  ProcessSpec,
} from '@git-averse/ports';

import { toBytes, utf8 } from '../internal/bytes.js';
import { abortedErr, fakeError, toAppError, type ErrorLike } from '../internal/errors.js';
import { sleep } from '../internal/flush.js';

import { describeMatcher, describeSpec, matchesSpec, type ArgvMatcher } from './argv-matcher.js';
import { FakeChild } from './fake-child.js';

/** A spawn the fake saw, with live views of what happened to the process afterwards. */
export interface RecordedSpawn {
  readonly spec: ProcessSpec;
  /** `spec.args`. */
  readonly args: readonly string[];
  /** stdin bytes received so far (spec bytes plus `writeStdin` data). */
  readonly stdin: Uint8Array;
  readonly stdinClosed: boolean;
  /** First kill mode requested, if any. */
  readonly killed: KillMode | undefined;
  /** Exit status once the process ended. */
  readonly exit: ProcessExit | undefined;
  /** Index (registration order) of the response that served it; `-1` when none matched. */
  readonly responseIndex: number;
  /** The spawn returned `Err` (scripted `spawnError`, unmatched argv or an aborted signal). */
  readonly failed: boolean;
}

/** Fluent description of what a matched process does. Every method returns the response. */
export interface ScriptedResponse {
  /** Appends stdout chunks: one chunk per string/array, or each element of a list. */
  stdout(data: Uint8Array | string | readonly (Uint8Array | string)[]): ScriptedResponse;
  /** Appends stderr output (one chunk). */
  stderr(data: Uint8Array | string): ScriptedResponse;
  /** Exit code (default 0). */
  exit(code: number): ScriptedResponse;
  /** Ends the process by a signal instead of an exit code (`code` is then `null`). */
  signal(name: string): ScriptedResponse;
  /** Waits `ms` (on the spawner's clock) before producing output and exiting. */
  delay(ms: number): ScriptedResponse;
  /** Produces the output but never exits on its own; a kill ends it with the kill's signal. */
  hang(): ScriptedResponse;
  /** Waits for stdin to be closed before producing output (like `git apply` reading a patch). */
  awaitStdinClose(): ScriptedResponse;
  /** `spawn` itself fails with this error (e.g. `NotFound` for a missing executable). */
  spawnError(error: ErrorLike): ScriptedResponse;
  /** Serves exactly `n` spawns (default 1). */
  times(n: number): ScriptedResponse;
  /** Serves any number of spawns (`verifyAllConsumed` then requires at least one). */
  persist(): ScriptedResponse;
}

/** Options of {@link FakeProcessSpawner}. */
export interface FakeProcessSpawnerOptions {
  /** Timer source for `delay()`; real time when absent. */
  readonly clock?: TimerSource;
}

class Response implements ScriptedResponse {
  readonly matcher: ArgvMatcher;
  readonly index: number;
  readonly out: Uint8Array[] = [];
  readonly err: Uint8Array[] = [];
  status: ProcessExit = { code: 0, signal: null };
  delayMs = 0;
  hangs = false;
  waitsForStdin = false;
  error: AppError | undefined;
  limit: number | undefined = 1;
  used = 0;

  constructor(matcher: ArgvMatcher, index: number) {
    this.matcher = matcher;
    this.index = index;
  }

  get available(): boolean {
    return this.limit === undefined || this.used < this.limit;
  }

  stdout(data: Uint8Array | string | readonly (Uint8Array | string)[]): this {
    if (typeof data === 'string' || data instanceof Uint8Array) this.out.push(toBytes(data));
    else for (const chunk of data) this.out.push(toBytes(chunk));
    return this;
  }

  stderr(data: Uint8Array | string): this {
    this.err.push(toBytes(data));
    return this;
  }

  exit(code: number): this {
    this.status = { code, signal: null };
    return this;
  }

  signal(name: string): this {
    this.status = { code: null, signal: name };
    return this;
  }

  delay(ms: number): this {
    this.delayMs = Math.max(0, ms);
    return this;
  }

  hang(): this {
    this.hangs = true;
    return this;
  }

  awaitStdinClose(): this {
    this.waitsForStdin = true;
    return this;
  }

  spawnError(error: ErrorLike): this {
    this.error = toAppError(error, 'spawn');
    return this;
  }

  times(n: number): this {
    if (!Number.isInteger(n) || n < 1) throw new RangeError('times(n) needs a positive integer');
    this.limit = n;
    return this;
  }

  persist(): this {
    this.limit = undefined;
    return this;
  }
}

/**
 * Spawner whose processes follow scripts registered with {@link FakeProcessSpawner.on}.
 *
 * Precedence: the first registered response (in registration order) that matches and is not
 * used up serves the spawn, so `on(x).stdout('1'); on(x).stdout('2')` answers two spawns in
 * order, and a specific response must be registered before a broad `persist()` one.
 *
 * A spawn nothing matches returns `Err(Internal)` and makes {@link verifyAllConsumed} fail.
 * An already aborted `o.signal` returns `Err(Cancelled)`; a later abort kills the process
 * (`'tree'`), which then exits with `SIGKILL`.
 */
export class FakeProcessSpawner implements ProcessSpawnerPort {
  readonly #responses: Response[] = [];
  readonly #calls: RecordedSpawn[] = [];
  readonly #unmatched: ProcessSpec[] = [];
  readonly #clock: TimerSource | undefined;
  #pid = 1000;

  constructor(opts: FakeProcessSpawnerOptions = {}) {
    this.#clock = opts.clock;
  }

  /** Registers a response for processes matching `match`; configure it fluently. */
  on(match: ArgvMatcher): ScriptedResponse {
    const r = new Response(match, this.#responses.length);
    this.#responses.push(r);
    return r;
  }

  /** Every spawn in order. */
  get calls(): readonly RecordedSpawn[] {
    return this.#calls;
  }

  /** Argument lists of every spawn, for snapshot assertions. */
  get argvs(): readonly (readonly string[])[] {
    return this.#calls.map((c) => c.args);
  }

  /**
   * Throws when a spawn matched nothing, or a response was not used as often as scripted
   * (`times(n)`: exactly n; `persist()`: at least once).
   */
  verifyAllConsumed(): void {
    const problems: string[] = [];
    for (const spec of this.#unmatched) problems.push(`unexpected spawn: ${describeSpec(spec)}`);
    for (const r of this.#responses) {
      const expected = r.limit ?? 1;
      if (r.used < expected) {
        problems.push(
          `response #${r.index} ${describeMatcher(r.matcher)} used ${r.used} of ${r.limit === undefined ? 'at least 1' : String(expected)} time(s)`,
        );
      }
    }
    if (problems.length > 0) {
      throw new Error(`FakeProcessSpawner.verifyAllConsumed:\n  ${problems.join('\n  ')}`);
    }
  }

  spawn(spec: ProcessSpec, o?: CallOptions): Result<ChildProcessHandle> {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) {
      this.#record(spec, undefined, -1, true);
      return aborted;
    }
    const response = this.#responses.find((r) => r.available && matchesSpec(r.matcher, spec));
    if (response === undefined) {
      this.#unmatched.push(spec);
      this.#record(spec, undefined, -1, true);
      return {
        ok: false,
        error: fakeError(
          'Internal',
          'spawn.unexpected',
          'FakeProcessSpawner: no scripted response matches this process.',
          { command: [spec.executable, ...spec.args] },
        ),
      };
    }
    response.used++;
    if (response.error !== undefined) {
      this.#record(spec, undefined, response.index, true);
      return { ok: false, error: response.error };
    }
    const child = new FakeChild(this.#pid++, spec, o?.signal, true);
    this.#record(spec, child, response.index, false);
    void this.#play(response, child);
    return ok(child);
  }

  async #play(r: Response, child: FakeChild): Promise<void> {
    if (r.delayMs > 0) {
      const wait = sleep(this.#clock, r.delayMs);
      await Promise.race([wait.done, child.exit]);
      wait.release();
    } else {
      await Promise.resolve();
    }
    if (r.waitsForStdin) await child.whenStdinClosed;
    if (child.exited !== undefined) return;
    for (const chunk of r.out) child.stdoutChannel.push(chunk);
    for (const chunk of r.err) child.stderrChannel.push(chunk);
    if (r.hangs) {
      child.stdoutChannel.end();
      child.stderrChannel.end();
      return;
    }
    child.finish(r.status);
  }

  #record(spec: ProcessSpec, child: FakeChild | undefined, index: number, failed: boolean): void {
    this.#calls.push({
      spec,
      args: spec.args,
      get stdin() {
        if (child !== undefined) return child.stdinBytes;
        return spec.stdin instanceof Uint8Array ? spec.stdin.slice() : utf8('');
      },
      get stdinClosed() {
        return child?.stdinClosed ?? true;
      },
      get killed() {
        return child?.killMode;
      },
      get exit() {
        return child?.exited;
      },
      responseIndex: index,
      failed,
    });
  }
}
