/**
 * Test helpers local to adapter-node. `@git-averse/testing` (M-09) is being built in the same
 * wave; these are the few pieces the adapter tests need until it lands.
 */
import { mkdtemp, realpath, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

import {
  createLogger,
  ok,
  type AsyncResult,
  type LogRecord,
  type Logger,
  type Release,
  type TimerSource,
} from '@git-averse/kernel';
import type { FileWatcherPort, ProcessSpec, WatchBatch, WatcherBackend } from '@git-averse/ports';

import { RingBufferSink } from '../log/sinks.js';

/** A fresh temporary directory (realpath'd) and its removal. */
export async function makeTempDir(
  prefix = 'ga-adapter-',
): Promise<{ readonly path: string; dispose(): Promise<void> }> {
  const path = await realpath(await mkdtemp(join(tmpdir(), prefix)));
  return {
    path,
    dispose: () => rm(path, { recursive: true, force: true, maxRetries: 5 }),
  };
}

/** Polls `predicate` until it holds or `timeoutMs` elapses (then throws with `message`). */
export async function eventually(
  predicate: () => boolean | Promise<boolean>,
  opts: {
    readonly timeoutMs?: number;
    readonly intervalMs?: number;
    readonly message?: string;
  } = {},
): Promise<void> {
  const deadline = Date.now() + (opts.timeoutMs ?? 5000);
  for (;;) {
    if (await predicate()) return;
    if (Date.now() > deadline) throw new Error(opts.message ?? 'condition not met in time');
    await new Promise((r) => setTimeout(r, opts.intervalMs ?? 10));
  }
}

/** A logger that records into a ring buffer. */
export function recordingLogger(capacity = 1000): {
  readonly logger: Logger;
  readonly records: () => readonly LogRecord[];
} {
  const sink = new RingBufferSink(capacity);
  return { logger: createLogger([sink], 'trace'), records: () => sink.snapshot() };
}

/** `node -e <script>` with an environment that holds only `PATH` (to find node) and `extra`. */
export function nodeScript(
  script: string,
  extra: Readonly<Record<string, string>> = {},
  more: Partial<ProcessSpec> = {},
): ProcessSpec {
  return {
    executable: process.execPath,
    args: ['-e', script],
    env: { PATH: dirname(process.execPath), ...extra },
    ...more,
  };
}

/** Collects an async byte stream. */
export async function collect(stream: AsyncIterable<Uint8Array>): Promise<Uint8Array> {
  const chunks: Uint8Array[] = [];
  let total = 0;
  for await (const c of stream) {
    chunks.push(c);
    total += c.byteLength;
  }
  const out = new Uint8Array(total);
  let offset = 0;
  for (const c of chunks) {
    out.set(c, offset);
    offset += c.byteLength;
  }
  return out;
}

export const text = (bytes: Uint8Array): string => new TextDecoder().decode(bytes);

/** Timers driven by `advance(ms)`. */
export class ManualTimers implements TimerSource {
  #now = 0;
  #seq = 0;
  readonly #pending = new Map<number, { readonly at: number; readonly fn: () => void }>();

  now(): number {
    return this.#now;
  }

  setTimeout(fn: () => void, ms: number): Release {
    const id = ++this.#seq;
    this.#pending.set(id, { at: this.#now + Math.max(0, ms), fn });
    return { release: () => this.#pending.delete(id) };
  }

  get pending(): number {
    return this.#pending.size;
  }

  advance(ms: number): void {
    this.#now += ms;
    for (const [id, t] of [...this.#pending].sort((a, b) => a[1].at - b[1].at)) {
      if (t.at > this.#now) continue;
      this.#pending.delete(id);
      t.fn();
    }
  }
}

/** A `FileWatcherPort` whose worktree watches are fired by `emit`. */
export class ManualWatcher implements FileWatcherPort {
  readonly backend: WatcherBackend = 'fs';
  readonly #subs = new Set<(b: WatchBatch) => void>();
  watchCalls = 0;

  watchGitDir(): AsyncResult<Release> {
    return Promise.resolve(ok({ release: () => undefined }));
  }

  watchWorktree(
    _root: string,
    _opts: { readonly ignore: readonly string[] },
    cb: (batch: WatchBatch) => void,
  ): AsyncResult<Release> {
    this.watchCalls++;
    this.#subs.add(cb);
    return Promise.resolve(ok({ release: () => this.#subs.delete(cb) }));
  }

  get subscribers(): number {
    return this.#subs.size;
  }

  emit(paths: readonly string[], overflow = false): void {
    for (const cb of [...this.#subs]) cb({ paths, overflow });
  }
}
