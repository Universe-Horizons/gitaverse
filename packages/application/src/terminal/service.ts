/** `TerminalService`: registry of terminal sessions per worktree over a `PtyPort`. */
import type { RepoId, RepoPath } from '@git-averse/domain';
import { parseRepoPath } from '@git-averse/domain';
import {
  AppError,
  EventBus,
  err,
  ok,
  type AsyncResult,
  type Logger,
  type Release,
  type Result,
  type TimerSource,
} from '@git-averse/kernel';

import type { RepositoryRegistry, RepositorySession } from '../session/index.js';

import { OutputBuffer } from './buffer.js';
import { CwdTracker } from './cwd.js';
import { terminalFail } from './support.js';
import type {
  OpenTerminalOptions,
  TerminalAttachment,
  TerminalCloseReason,
  TerminalEventMap,
  TerminalExit,
  TerminalFilter,
  TerminalId,
  TerminalInfo,
  TerminalPty,
  TerminalPtyPort,
  TerminalShellSpec,
} from './types.js';

/** Defaults; each is overridable through {@link TerminalServiceDeps}. */
export const terminalDefaults = {
  /** Replay buffer per terminal, in UTF-16 code units. */
  bufferChars: 1024 * 1024,
  /** Largest single `write`, in UTF-16 code units. */
  maxWriteChars: 1024 * 1024,
  maxPerWorktree: 8,
  maxTotal: 64,
  /** How long `close` waits for the process after SIGHUP before SIGKILL. */
  closeGraceMs: 2000,
} as const;

/** Dependencies of {@link TerminalService}. */
export interface TerminalServiceDeps {
  readonly pty: TerminalPtyPort;
  /** The shell every terminal runs (chosen by the host, e.g. from the environment). */
  readonly shell: TerminalShellSpec;
  /** Timers for the close grace period. */
  readonly clock: TimerSource;
  readonly logger?: Logger;
  /**
   * Lists the worktrees of a session's repository, so `open` may target a linked worktree.
   * Without it only the session's own worktree is accepted.
   */
  readonly listWorktrees?: (
    session: RepositorySession,
    signal?: AbortSignal,
  ) => AsyncResult<readonly RepoPath[]>;
  readonly bufferChars?: number;
  readonly maxWriteChars?: number;
  readonly maxPerWorktree?: number;
  readonly maxTotal?: number;
  readonly closeGraceMs?: number;
  /** Id source (default: `term-1`, `term-2`, ...). */
  readonly newId?: () => string;
}

interface Entry {
  readonly id: TerminalId;
  readonly repoId: RepoId;
  readonly worktree: RepoPath;
  readonly pty: TerminalPty;
  readonly buffer: OutputBuffer;
  readonly cwdTracker: CwdTracker;
  readonly listeners: Set<(chunk: string, offset: number) => void>;
  readonly releases: Release[];
  cwd: string;
  cols: number;
  rows: number;
  exit: TerminalExit | undefined;
  /** True from the moment shutdown starts (before the kill, which may report the exit synchronously). */
  closing: boolean;
  /** The shutdown in progress; every closer awaits the same promise. */
  shutdown: Promise<void> | undefined;
}

const envKey = /^[A-Za-z_][A-Za-z0-9_]*$/;

/** Normalises a worktree path for comparison (separators and trailing slash). */
function samePath(a: string, b: string): boolean {
  const n = (p: string): string => {
    const s = p.replace(/\\/g, '/');
    return s.length > 1 ? s.replace(/\/+$/, '') : s;
  };
  return n(a) === n(b);
}

/**
 * Owns the terminals of the open repositories. Output is buffered (bounded) so a view that
 * attaches late can replay it; the shell's reported working directory is tracked; terminals
 * end with their process, `close`, `closeSession` (a repository was closed) or `dispose`.
 *
 * Output is never logged: it may contain secrets typed or printed by the user.
 */
export class TerminalService {
  /** Lifecycle and output events (Observer). */
  readonly events = new EventBus<TerminalEventMap>();

  readonly #deps: TerminalServiceDeps;
  readonly #entries = new Map<TerminalId, Entry>();
  readonly #bufferChars: number;
  readonly #maxWrite: number;
  readonly #maxPerWorktree: number;
  readonly #maxTotal: number;
  readonly #graceMs: number;
  readonly #newId: () => string;
  #counter = 0;
  #disposed = false;

  constructor(deps: TerminalServiceDeps) {
    this.#deps = deps;
    this.#bufferChars = deps.bufferChars ?? terminalDefaults.bufferChars;
    this.#maxWrite = deps.maxWriteChars ?? terminalDefaults.maxWriteChars;
    this.#maxPerWorktree = deps.maxPerWorktree ?? terminalDefaults.maxPerWorktree;
    this.#maxTotal = deps.maxTotal ?? terminalDefaults.maxTotal;
    this.#graceMs = deps.closeGraceMs ?? terminalDefaults.closeGraceMs;
    this.#newId = deps.newId ?? ((): string => `term-${String(++this.#counter)}`);
  }

  /**
   * Starts a terminal in a worktree of `session`'s repository.
   *
   * @returns Err `InvalidArgument` (bad worktree, size or environment), `PreconditionFailed`
   * (bare repository, limit reached, service disposed), `Cancelled`, and the pty port's errors
   * (`NotFound`, `Unsupported`, `Io`).
   */
  async open(
    session: RepositorySession,
    options: OpenTerminalOptions = {},
  ): AsyncResult<TerminalId> {
    if (this.#disposed)
      return terminalFail('PreconditionFailed', 'disposed', 'Terminals are shut down.');
    if (options.signal?.aborted === true) return err(abortError());
    const env = validateEnv(options.env);
    if (!env.ok) return env;
    const wt = await this.#resolveWorktree(session, options.worktree, options.signal);
    if (!wt.ok) return wt;
    // State may have changed while awaiting.
    if (isAborted(options.signal)) return err(abortError());
    if (this.#isDisposed())
      return terminalFail('PreconditionFailed', 'disposed', 'Terminals are shut down.');
    if (this.#entries.size >= this.#maxTotal) {
      return terminalFail('PreconditionFailed', 'tooMany', 'Too many terminals are open.', {
        max: this.#maxTotal,
      });
    }
    let inWorktree = 0;
    for (const e of this.#entries.values()) {
      if (e.repoId === session.id && samePath(e.worktree, wt.value)) inWorktree++;
    }
    if (inWorktree >= this.#maxPerWorktree) {
      return terminalFail(
        'PreconditionFailed',
        'tooManyInWorktree',
        'Too many terminals in this worktree.',
        {
          max: this.#maxPerWorktree,
        },
      );
    }
    const spawned = this.#deps.pty.spawn(this.#deps.shell, {
      cwd: wt.value,
      ...(env.value === undefined ? {} : { env: env.value }),
      ...(options.cols === undefined ? {} : { cols: options.cols }),
      ...(options.rows === undefined ? {} : { rows: options.rows }),
    });
    if (!spawned.ok) return spawned;
    const pty = spawned.value;
    const id = this.#newId() as TerminalId; // TerminalId is a brand over the service's own id string
    if (this.#entries.has(id)) {
      // A defective injected id source must not let one terminal shadow (and leak) another.
      pty.kill('SIGKILL');
      return terminalFail('Internal', 'duplicateId', 'Terminal id already in use.', { id });
    }
    const entry: Entry = {
      id,
      repoId: session.id,
      worktree: wt.value,
      pty,
      buffer: new OutputBuffer(this.#bufferChars),
      cwdTracker: new CwdTracker(),
      listeners: new Set(),
      releases: [],
      cwd: wt.value,
      cols: pty.cols,
      rows: pty.rows,
      exit: undefined,
      closing: false,
      shutdown: undefined,
    };
    this.#entries.set(id, entry);
    entry.releases.push(
      pty.onData((chunk) => {
        this.#onData(entry, chunk);
      }),
      pty.onExit((exit) => {
        this.#onExit(entry, exit);
      }),
    );
    this.#deps.logger?.debug('terminal opened', { id, repoId: session.id, pid: pty.pid });
    this.#emit('terminal.opened', { info: this.#info(entry) });
    return ok(id);
  }

  /** Sends keyboard input. Err `NotFound`, `InvalidArgument` (too large), `PreconditionFailed` (exited). */
  write(id: TerminalId, data: string): Result<void> {
    const e = this.#live(id);
    if (!e.ok) return e;
    if (data.length > this.#maxWrite) {
      return terminalFail('InvalidArgument', 'writeTooLarge', 'The input is too large.', {
        max: this.#maxWrite,
      });
    }
    if (e.value.exit !== undefined) {
      return terminalFail('PreconditionFailed', 'exited', 'The terminal process has ended.');
    }
    return e.value.pty.write(data);
  }

  /** Resizes a terminal. Err `NotFound`, `InvalidArgument` (size), `PreconditionFailed` (exited). */
  resize(id: TerminalId, cols: number, rows: number): Result<void> {
    const e = this.#live(id);
    if (!e.ok) return e;
    if (!Number.isInteger(cols) || !Number.isInteger(rows) || cols < 1 || rows < 1) {
      return terminalFail(
        'InvalidArgument',
        'size',
        'The terminal size must be positive integers.',
      );
    }
    if (e.value.exit !== undefined) {
      return terminalFail('PreconditionFailed', 'exited', 'The terminal process has ended.');
    }
    const r = e.value.pty.resize(cols, rows);
    if (!r.ok) return r;
    e.value.cols = cols;
    e.value.rows = rows;
    this.#emit('terminal.resized', { id, cols, rows });
    return ok(undefined);
  }

  /**
   * Ends a terminal and forgets it: SIGHUP, then SIGKILL after the grace period. Resolves when
   * the process ended. Err `NotFound` for an unknown (or already closed) terminal.
   */
  async close(id: TerminalId): AsyncResult<void> {
    const e = this.#entries.get(id);
    if (e === undefined)
      return terminalFail('NotFound', 'notFound', 'There is no such terminal.', { id });
    await this.#shutdown(e, 'requested');
    return ok(undefined);
  }

  /** Closes every terminal of a repository (call when its session closes). */
  async closeSession(repoId: RepoId, reason: TerminalCloseReason = 'sessionClosed'): Promise<void> {
    const list = [...this.#entries.values()].filter((e) => e.repoId === repoId);
    await Promise.all(list.map((e) => this.#shutdown(e, reason)));
  }

  /** Closes a repository's terminals whenever `registry` closes its session. */
  watchRegistry(registry: RepositoryRegistry): Release {
    return registry.events.on('repo.closed', ({ id }) => {
      void this.closeSession(id);
    });
  }

  /**
   * Subscribes to a terminal's output. The replay (buffered earlier output) and the listener's
   * first chunk follow each other without a gap or an overlap.
   */
  attach(
    id: TerminalId,
    listener: (chunk: string, offset: number) => void,
  ): Result<TerminalAttachment> {
    const e = this.#entries.get(id);
    if (e === undefined)
      return terminalFail('NotFound', 'notFound', 'There is no such terminal.', { id });
    const replay = e.buffer.snapshot();
    const offset = e.buffer.total;
    e.listeners.add(listener);
    return ok({
      replay,
      truncated: e.buffer.truncated,
      offset,
      release: () => {
        e.listeners.delete(listener);
      },
    });
  }

  get(id: TerminalId): TerminalInfo | undefined {
    const e = this.#entries.get(id);
    return e === undefined ? undefined : this.#info(e);
  }

  list(filter: TerminalFilter = {}): readonly TerminalInfo[] {
    const out: TerminalInfo[] = [];
    for (const e of this.#entries.values()) {
      if (filter.repoId !== undefined && e.repoId !== filter.repoId) continue;
      if (filter.worktree !== undefined && !samePath(e.worktree, filter.worktree)) continue;
      out.push(this.#info(e));
    }
    return out;
  }

  /** Closes every terminal; the service refuses new ones afterwards. Idempotent; never rejects. */
  async dispose(): Promise<void> {
    this.#disposed = true;
    await Promise.all([...this.#entries.values()].map((e) => this.#shutdown(e, 'serviceDisposed')));
    this.events.clear();
  }

  #isDisposed(): boolean {
    return this.#disposed;
  }

  #live(id: TerminalId): Result<Entry> {
    const e = this.#entries.get(id);
    if (e === undefined || e.closing) {
      return terminalFail('NotFound', 'notFound', 'There is no such terminal.', { id });
    }
    return ok(e);
  }

  async #resolveWorktree(
    session: RepositorySession,
    requested: string | undefined,
    signal: AbortSignal | undefined,
  ): AsyncResult<RepoPath> {
    const own = session.info.worktree;
    if (requested === undefined) {
      if (own === null) {
        return terminalFail('PreconditionFailed', 'bare', 'A bare repository has no worktree.');
      }
      return ok(own);
    }
    const parsed = parseRepoPath(requested);
    if (!parsed.ok) return parsed;
    if (own !== null && samePath(own, parsed.value)) return ok(own);
    if (this.#deps.listWorktrees !== undefined) {
      const known = await this.#deps.listWorktrees(session, signal);
      if (!known.ok) return known;
      const hit = known.value.find((w) => samePath(w, parsed.value));
      if (hit !== undefined) return ok(hit);
    }
    return terminalFail(
      'InvalidArgument',
      'unknownWorktree',
      'The path is not a worktree of this repository.',
      {
        path: requested,
      },
    );
  }

  #info(e: Entry): TerminalInfo {
    return {
      id: e.id,
      repoId: e.repoId,
      worktree: e.worktree,
      cwd: e.cwd,
      state: e.exit === undefined ? 'running' : 'exited',
      ...(e.exit === undefined ? {} : { exit: e.exit }),
      cols: e.cols,
      rows: e.rows,
      pid: e.pty.pid,
      bufferedChars: e.buffer.size,
    };
  }

  #onData(e: Entry, chunk: string): void {
    if (e.closing || this.#entries.get(e.id) !== e) return;
    const offset = e.buffer.total;
    e.buffer.append(chunk);
    for (const l of [...e.listeners]) {
      try {
        l(chunk, offset);
      } catch (error: unknown) {
        this.#deps.logger?.error('terminal listener threw', { id: e.id, error });
      }
    }
    this.#emit('terminal.data', { id: e.id, data: chunk, offset });
    const cwd = e.cwdTracker.feed(chunk);
    if (cwd !== undefined && cwd !== e.cwd) {
      e.cwd = cwd;
      this.#emit('terminal.cwd', { id: e.id, cwd });
    }
  }

  #onExit(e: Entry, exit: TerminalExit): void {
    if (e.exit !== undefined || this.#entries.get(e.id) !== e) return;
    e.exit = exit;
    if (!e.closing) this.#emit('terminal.exited', { id: e.id, exit });
  }

  #shutdown(e: Entry, reason: TerminalCloseReason): Promise<void> {
    if (e.shutdown === undefined) {
      e.closing = true;
      e.shutdown = this.#doShutdown(e, reason);
    }
    return e.shutdown;
  }

  async #doShutdown(e: Entry, reason: TerminalCloseReason): Promise<void> {
    if (e.exit === undefined) {
      e.pty.kill('SIGHUP');
      let timer: Release | undefined;
      const escalate = new Promise<void>((resolve) => {
        timer = this.#deps.clock.setTimeout(() => {
          e.pty.kill('SIGKILL');
          resolve();
        }, this.#graceMs);
      });
      await Promise.race([e.pty.exit.catch(() => undefined), escalate]);
      timer?.release();
      // After SIGKILL the exit is imminent; do not hang forever on a broken backend.
      await Promise.race([e.pty.exit.catch(() => undefined), escalate]);
    }
    for (const r of e.releases) r.release();
    e.listeners.clear();
    this.#entries.delete(e.id);
    this.#deps.logger?.debug('terminal closed', { id: e.id, reason });
    this.#emit('terminal.closed', { id: e.id, reason });
  }

  #emit<K extends keyof TerminalEventMap>(k: K, event: TerminalEventMap[K]): void {
    try {
      this.events.emit(k, event);
    } catch (error: unknown) {
      // Listener exceptions are defects; they must not break the pty callback or lifecycle.
      this.#deps.logger?.error('terminal event listener threw', { event: k, error });
    }
  }
}

function isAborted(signal: AbortSignal | undefined): boolean {
  return signal?.aborted === true;
}

function abortError(): AppError {
  return AppError.cancelled();
}

function validateEnv(
  env: Readonly<Record<string, string>> | undefined,
): Result<Readonly<Record<string, string>> | undefined> {
  if (env === undefined) return ok(undefined);
  for (const [k, v] of Object.entries(env)) {
    if (!envKey.test(k) || typeof v !== 'string' || v.includes('\0')) {
      return terminalFail('InvalidArgument', 'env', 'Invalid environment variable.', { name: k });
    }
  }
  return ok(env);
}
