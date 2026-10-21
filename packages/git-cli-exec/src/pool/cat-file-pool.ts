/**
 * `CatFileBatchPool`: long-lived `git cat-file --batch-command` processes that amortise spawn
 * cost for object reads (architecture.md §5 "Object pool", §9.7).
 */
import { parseOid, type Oid, type RepositoryInfo } from '@git-averse/domain';
import {
  AppError,
  abortReason,
  deferred,
  err,
  linkSignals,
  ok,
  onAbort,
  timeoutSignal,
  type AsyncResult,
  type CallOptions,
  type Deferred,
  type Release,
  type Result,
  type TimerSource,
} from '@git-averse/kernel';

import { GitCommandBuilder } from '../command/builder.js';
import type { GitRunner, GitStream } from '../exec/executor.js';
import { concatBytes } from '../exec/text-queue.js';
import type { GitInstallation } from '../locate/installation.js';

import { ByteReader } from './byte-reader.js';

/** Options of {@link CatFileBatchPool}. */
export interface CatFileBatchPoolOptions {
  /** Most processes alive at once (≥ 1). */
  readonly max: number;
  /** An idle process is stopped after this many ms. */
  readonly idleMs: number;
  /** Objects up to this size are read through the pool; bigger ones by a streaming `cat-file`. */
  readonly inlineMaxBytes: number;
  /** Additive: the installation that builds the commands (the sketch's executor has none). */
  readonly installation: GitInstallation;
  /** Additive: timer source for idle kills. */
  readonly clock: TimerSource;
  /** Additive: default byte cap of a streamed (big) object read (default 16 MiB). */
  readonly maxBodyBytes?: number;
}

/** Header of an object. */
export interface ObjectInfo {
  readonly oid: Oid;
  readonly type: string;
  readonly size: number;
}

/** An object with (possibly truncated) content. */
export interface ObjectContent extends ObjectInfo {
  readonly body: Uint8Array;
  /** True when `body` holds fewer than `size` bytes (the byte cap was reached). */
  readonly truncated: boolean;
}

/** Options of {@link CatFileBatchPool.read}. */
export interface ObjectReadOptions extends CallOptions {
  /** Byte cap for objects above `inlineMaxBytes` (default `maxBodyBytes`). */
  readonly maxBytes?: number;
}

/** Pool counters. */
export interface CatFilePoolStats {
  readonly processes: number;
  readonly busy: number;
  readonly waiting: number;
  readonly spawned: number;
  readonly evicted: number;
}

interface Proc {
  readonly stream: GitStream;
  readonly reader: ByteReader;
  /** Ends the process; while it still waits for a scheduler slot this means it never spawns. */
  readonly abort: AbortController;
  busy: boolean;
  dead: boolean;
  idle?: Release;
}

interface Waiter {
  readonly done: Deferred<Result<Proc>>;
  readonly stop: Release;
}

const utf8 = new TextEncoder();
const latin = new TextDecoder('utf-8', { fatal: false });
const headerPattern = /^([0-9a-f]{40}|[0-9a-f]{64}) (\S+) (\d+)$/;
const defaultMaxBodyBytes = 16 * 1024 * 1024;

function poolError(
  code: 'Io' | 'ParseError' | 'Cancelled',
  key: string,
  fallback: string,
): AppError {
  return AppError.create({ code, message: { key: `error.catFile.${key}`, fallback } });
}

/**
 * A capped pool of `git cat-file --batch-command` processes for one repository.
 *
 * - A request takes an idle process or spawns a new one (up to `max`), so a slow request never
 *   blocks the next one while capacity remains (head-of-line avoidance); beyond `max` requests
 *   queue in FIFO order.
 * - Objects larger than `inlineMaxBytes` are not read through the pool: a dedicated
 *   `git cat-file <type> <oid>` streams them up to a byte cap and reports `truncated`.
 * - Aborting a request while its response is being read kills and evicts that process (its
 *   protocol position is unknown); aborting while queued just leaves the queue.
 * - Idle processes are stopped after `idleMs`; `dispose()` stops every process and waits for
 *   them to exit (pack files can then be deleted on Windows, e.g. before `gc`).
 *
 * Specs are passed on stdin, never in argv; they must not contain LF, CR or NUL.
 */
export class CatFileBatchPool {
  readonly #executor: GitRunner;
  readonly #repo: RepositoryInfo;
  readonly #opts: CatFileBatchPoolOptions;
  readonly #procs: Proc[] = [];
  readonly #waiters: Waiter[] = [];
  #disposed = false;
  #spawned = 0;
  #evicted = 0;

  constructor(executor: GitRunner, repo: RepositoryInfo, opts: CatFileBatchPoolOptions) {
    if (!Number.isInteger(opts.max) || opts.max < 1) throw new RangeError('max must be ≥ 1');
    if (!(opts.idleMs > 0)) throw new RangeError('idleMs must be positive');
    if (!Number.isInteger(opts.inlineMaxBytes) || opts.inlineMaxBytes < 0) {
      throw new RangeError('inlineMaxBytes must be a non-negative integer');
    }
    this.#executor = executor;
    this.#repo = repo;
    this.#opts = opts;
  }

  /** Current counters. */
  get stats(): CatFilePoolStats {
    return Object.freeze({
      processes: this.#procs.length,
      busy: this.#procs.filter((p) => p.busy).length,
      waiting: this.#waiters.length,
      spawned: this.#spawned,
      evicted: this.#evicted,
    });
  }

  /**
   * Object id, type and size of `spec` (`HEAD:path`, an oid, `v1^{tree}`...).
   *
   * @returns Err with `NotFound` (missing object), `UnknownRevision` (ambiguous), `InvalidArgument`
   * (bad spec), `Cancelled`, `Timeout`, `Io` (the process died) or `ParseError`.
   */
  info(spec: string, o?: CallOptions): AsyncResult<ObjectInfo> {
    return this.#withProc(spec, o, (p) => this.#info(p, spec));
  }

  /**
   * Header and content of `spec`. Objects above `inlineMaxBytes` are streamed by a separate
   * process and capped at `o.maxBytes` (`truncated` is then true).
   *
   * @returns the same errors as {@link info}.
   */
  async read(spec: string, o?: ObjectReadOptions): AsyncResult<ObjectContent> {
    let big: ObjectInfo | undefined;
    const inline = await this.#withProc(
      spec,
      o,
      async (p): Promise<Result<ObjectContent | undefined>> => {
        const header = await this.#info(p, spec);
        if (!header.ok) return header;
        if (header.value.size > this.#opts.inlineMaxBytes) {
          big = header.value;
          return ok(undefined);
        }
        return this.#contents(p, header.value);
      },
    );
    if (!inline.ok) return inline;
    if (inline.value !== undefined) return ok(inline.value);
    if (big === undefined) return err(poolError('Io', 'state', 'Unexpected pool state.'));
    return this.#streamBig(big, o);
  }

  /** Stops every process (waiting for exit) and fails queued and later requests. Idempotent. */
  async dispose(): Promise<void> {
    if (!this.#disposed) {
      this.#disposed = true;
      for (const w of this.#waiters.splice(0)) {
        w.stop.release();
        w.done.resolve(err(this.#disposedError()));
      }
    }
    const procs = [...this.#procs];
    for (const p of procs) this.#stop(p, p.busy);
    await Promise.all(procs.map((p) => p.stream.done));
  }

  #disposedError(): AppError {
    return poolError('Cancelled', 'disposed', 'The object reader was closed.');
  }

  /** Read through a call so that an earlier `#disposed` check is not narrowed across awaits. */
  #isDisposed(): boolean {
    return this.#disposed;
  }

  async #withProc<T>(
    spec: string,
    o: CallOptions | undefined,
    body: (p: Proc) => AsyncResult<T>,
  ): AsyncResult<T> {
    if (spec === '' || /[\r\n\0]/.test(spec)) {
      return err(
        AppError.create({
          code: 'InvalidArgument',
          message: { key: 'error.catFile.spec', fallback: 'Invalid object name.' },
        }),
      );
    }
    if (this.#disposed) return err(this.#disposedError());
    const deadline =
      o?.timeoutMs === undefined
        ? undefined
        : timeoutSignal(this.#opts.clock, Math.max(0, o.timeoutMs));
    const linked = linkSignals(o?.signal, deadline?.signal);
    try {
      const got = await this.#acquire(linked.signal);
      if (!got.ok) return got;
      const p = got.value;
      const watch = onAbort(linked.signal, () => {
        this.#evict(p);
      });
      let r: Result<T>;
      try {
        r = await body(p);
      } finally {
        watch.release();
      }
      if (linked.signal.aborted) {
        this.#evict(p);
        return err(abortReason(linked.signal));
      }
      if (!r.ok && (r.error.code === 'Io' || r.error.code === 'ParseError')) {
        this.#evict(p);
        // The protocol broke because dispose() ended the process, not because git misbehaved.
        if (this.#isDisposed()) return err(this.#disposedError());
      } else {
        this.#release(p);
      }
      return r;
    } finally {
      linked.release();
      deadline?.release();
    }
  }

  #acquire(signal: AbortSignal): AsyncResult<Proc> {
    if (signal.aborted) return Promise.resolve(err(abortReason(signal)));
    const idle = this.#procs.find((p) => !p.busy && !p.dead);
    if (idle !== undefined) {
      idle.busy = true;
      idle.idle?.release();
      delete idle.idle;
      return Promise.resolve(ok(idle));
    }
    if (this.#procs.length < this.#opts.max) return Promise.resolve(ok(this.#spawn()));
    const done = deferred<Result<Proc>>();
    const waiter: Waiter = {
      done,
      stop: onAbort(signal, () => {
        const i = this.#waiters.indexOf(waiter);
        if (i >= 0) this.#waiters.splice(i, 1);
        done.resolve(err(abortReason(signal)));
      }),
    };
    this.#waiters.push(waiter);
    return done.promise;
  }

  #spawn(): Proc {
    const cmd = GitCommandBuilder.for(this.#repo, this.#opts.installation)
      .sub('cat-file')
      .flag('--batch-command')
      .readOnly()
      .interactiveStdin()
      .timeout(Number.POSITIVE_INFINITY)
      .build();
    const abort = new AbortController();
    // Pool processes are long-lived and must not hold reserved interactive slots. The signal lets
    // an eviction or `dispose()` drop a process that is still waiting for a scheduler slot.
    const stream = this.#executor.stream(cmd, { priority: 'visible', signal: abort.signal });
    const p: Proc = {
      stream,
      reader: new ByteReader(stream.stdout),
      abort,
      busy: true,
      dead: false,
    };
    this.#procs.push(p);
    this.#spawned++;
    void stream.done.then(() => {
      p.dead = true;
      this.#remove(p);
    });
    return p;
  }

  #release(p: Proc): void {
    if (p.dead) {
      this.#remove(p);
      return;
    }
    const w = this.#waiters.shift();
    if (w !== undefined) {
      w.stop.release();
      w.done.resolve(ok(p));
      return;
    }
    p.busy = false;
    p.idle = this.#opts.clock.setTimeout(() => {
      delete p.idle;
      if (!p.busy) this.#stop(p, false);
    }, this.#opts.idleMs);
  }

  /**
   * Ends a process: EOF on stdin when idle (git exits cleanly), an abort when mid-request (kills
   * a running process; a process still queued in the scheduler is dropped without spawning).
   */
  #stop(p: Proc, kill: boolean): void {
    p.idle?.release();
    delete p.idle;
    p.dead = true;
    this.#remove(p);
    if (kill) p.abort.abort();
    else p.stream.stdin.close();
  }

  #evict(p: Proc): void {
    if (!p.dead) this.#evicted++;
    this.#stop(p, true);
  }

  #remove(p: Proc): void {
    const i = this.#procs.indexOf(p);
    if (i < 0) return;
    this.#procs.splice(i, 1);
    // Capacity freed: a waiter may now spawn a fresh process.
    if (!this.#disposed && this.#waiters.length > 0 && this.#procs.length < this.#opts.max) {
      const w = this.#waiters.shift();
      if (w !== undefined) {
        w.stop.release();
        w.done.resolve(ok(this.#spawn()));
      }
    }
  }

  async #info(p: Proc, spec: string): AsyncResult<ObjectInfo> {
    await p.stream.stdin.write(utf8.encode(`info ${spec}\n`));
    return this.#readHeader(p, spec);
  }

  async #readHeader(p: Proc, spec: string): AsyncResult<ObjectInfo> {
    const line = await p.reader.readLine();
    if (line === undefined)
      return err(poolError('Io', 'ended', 'The object reader stopped unexpectedly.'));
    const text = latin.decode(line);
    const m = headerPattern.exec(text);
    if (m !== null) {
      const oid = parseOid(m[1] ?? '');
      if (!oid.ok) return oid;
      return ok({ oid: oid.value, type: m[2] ?? '', size: Number(m[3]) });
    }
    if (text === `${spec} missing`) {
      return err(
        AppError.create({
          code: 'NotFound',
          message: {
            key: 'error.catFile.missing',
            fallback: 'The object {spec} does not exist.',
            params: { spec },
          },
        }),
      );
    }
    if (text === `${spec} ambiguous`) {
      return err(
        AppError.create({
          code: 'UnknownRevision',
          message: {
            key: 'error.catFile.ambiguous',
            fallback: 'The object name {spec} is ambiguous.',
            params: { spec },
          },
        }),
      );
    }
    return err(poolError('ParseError', 'header', 'Unexpected object reader output.'));
  }

  async #contents(p: Proc, header: ObjectInfo): AsyncResult<ObjectContent> {
    await p.stream.stdin.write(utf8.encode(`contents ${header.oid}\n`));
    const again = await this.#readHeader(p, header.oid);
    if (!again.ok) return again;
    if (again.value.oid !== header.oid || again.value.size !== header.size) {
      return err(poolError('ParseError', 'mismatch', 'Unexpected object reader output.'));
    }
    const body = await p.reader.readExact(header.size);
    const lf = await p.reader.readExact(1);
    if (body === undefined || lf === undefined) {
      return err(poolError('Io', 'ended', 'The object reader stopped unexpectedly.'));
    }
    if (lf[0] !== 0x0a)
      return err(poolError('ParseError', 'terminator', 'Unexpected object reader output.'));
    return ok({ ...header, body, truncated: false });
  }

  async #streamBig(header: ObjectInfo, o?: ObjectReadOptions): AsyncResult<ObjectContent> {
    if (this.#disposed) return err(this.#disposedError());
    const cap = Math.max(0, o?.maxBytes ?? this.#opts.maxBodyBytes ?? defaultMaxBodyBytes);
    const want = Math.min(cap, header.size);
    const cmd = GitCommandBuilder.for(this.#repo, this.#opts.installation)
      .sub('cat-file')
      .arg(header.type)
      .arg(header.oid)
      .readOnly()
      .build();
    const s = this.#executor.stream(cmd, o);
    const chunks: Uint8Array[] = [];
    let got = 0;
    const capped = want < header.size;
    if (want > 0) {
      for await (const chunk of s.stdout) {
        chunks.push(chunk);
        got += chunk.length;
        // Leaving the loop cancels the stream, which kills the (read-only) process.
        if (capped && got >= want) break;
      }
    } else {
      s.stdout.cancel();
    }
    const done = await s.done;
    if (o?.signal?.aborted === true) return err(abortReason(o.signal));
    if (!done.ok && !(capped && got >= want)) return done;
    if (got < want) return err(poolError('Io', 'short', 'The object content ended early.'));
    const body = concatBytes(chunks, want);
    return ok({ ...header, body, truncated: body.length < header.size });
  }
}
