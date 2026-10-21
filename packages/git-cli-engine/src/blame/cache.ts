/** Blame cache keyed by (repository, commit, path, options) and the port that uses it. */
import type { RepoRelativePath, RepositoryInfo, Revspec } from '@git-averse/domain';
import {
  abortReason,
  createResultStream,
  err,
  ok,
  type CallOptions,
  type ResultStream,
  type StreamSummary,
  type Result,
} from '@git-averse/kernel';

import type { BlameCli } from './blame-cli.js';
import type { BlameHunk, BlameOptions, BlamePort } from './types.js';

/** Default capacity of a {@link BlameCache}: 32 MiB of estimated hunk data. */
export const defaultBlameCacheBytes = 32 * 1024 * 1024;

const hunkOverhead = 512;
const lineOverhead = 16;

/** A rough in-memory size of `hunks` (UTF-16 strings plus per-object overhead). */
export function estimateHunksBytes(hunks: readonly BlameHunk[]): number {
  let n = 0;
  for (const h of hunks) {
    n += hunkOverhead + 2 * (h.summary.length + h.path.length);
    for (const l of h.lines) n += lineOverhead + 2 * l.length;
  }
  return n;
}

interface Entry {
  readonly hunks: readonly BlameHunk[];
  readonly bytes: number;
  readonly repoId: string;
}

/**
 * A least-recently-used cache of completed blames. Keys name an immutable commit, so entries
 * never go stale; they are only evicted by capacity or {@link clear}/{@link invalidateRepo}.
 * A result larger than the capacity is not stored.
 */
export class BlameCache {
  readonly #max: number;
  readonly #entries = new Map<string, Entry>();
  #bytes = 0;

  constructor(maxBytes: number = defaultBlameCacheBytes) {
    this.#max = Math.max(0, maxBytes);
  }

  /** The cache key of one blame. */
  static key(
    repo: RepositoryInfo,
    oid: string,
    path: RepoRelativePath,
    opts: BlameOptions,
  ): string {
    const flags = `${opts.ignoreWhitespace === true ? 'w' : ''}${opts.moves === true ? 'M' : ''}${
      opts.copies === true ? 'C' : ''
    }`;
    return [repo.id, repo.commonDir, oid, flags, path].join('\0');
  }

  get(key: string): readonly BlameHunk[] | undefined {
    const e = this.#entries.get(key);
    if (e === undefined) return undefined;
    // Refresh recency.
    this.#entries.delete(key);
    this.#entries.set(key, e);
    return e.hunks;
  }

  set(key: string, repoId: string, hunks: readonly BlameHunk[]): boolean {
    const bytes = estimateHunksBytes(hunks);
    this.#delete(key);
    if (bytes > this.#max) return false;
    this.#entries.set(key, { hunks, bytes, repoId });
    this.#bytes += bytes;
    for (const [k, e] of this.#entries) {
      if (this.#bytes <= this.#max) break;
      this.#entries.delete(k);
      this.#bytes -= e.bytes;
    }
    return true;
  }

  /** Drops every entry of one repository. */
  invalidateRepo(repoId: string): void {
    for (const [k, e] of this.#entries) if (e.repoId === repoId) this.#delete(k);
  }

  clear(): void {
    this.#entries.clear();
    this.#bytes = 0;
  }

  /** The capacity in estimated bytes. */
  get maxBytes(): number {
    return this.#max;
  }

  get size(): number {
    return this.#entries.size;
  }

  get bytes(): number {
    return this.#bytes;
  }

  #delete(key: string): void {
    const e = this.#entries.get(key);
    if (e === undefined) return;
    this.#entries.delete(key);
    this.#bytes -= e.bytes;
  }
}

/**
 * Decorator that serves repeated blames from a {@link BlameCache}. The revision is first
 * resolved to a commit id, so a moving ref (`HEAD`, a branch) never returns stale data; only
 * fully successful runs are stored. A hit replays the stored hunks without starting git.
 */
export class CachingBlamePort implements BlamePort {
  readonly #inner: BlameCli;
  readonly #cache: BlameCache;

  constructor(inner: BlameCli, cache: BlameCache) {
    this.#inner = inner;
    this.#cache = cache;
  }

  blame(
    repo: RepositoryInfo,
    rev: Revspec,
    path: RepoRelativePath,
    opts: BlameOptions,
    o?: CallOptions,
  ): ResultStream<BlameHunk> {
    return createResultStream<BlameHunk>(
      async (push, signal): Promise<Result<StreamSummary>> => {
        const call: CallOptions = { ...o, signal };
        const oid = await this.#inner.resolve(repo, rev, call);
        if (!oid.ok) return oid;
        const key = BlameCache.key(repo, oid.value, path, opts);
        const cached = this.#cache.get(key);
        if (cached !== undefined) {
          let count = 0;
          for (const h of cached) {
            if (signal.aborted) return err(abortReason(signal));
            await push(h);
            count++;
          }
          return ok({ count, partial: false });
        }
        const source = this.#inner.blame(repo, oid.value, path, opts, call);
        // Hunks are kept for the cache only while they fit: a blame larger than the cache is
        // streamed through without being buffered.
        let all: BlameHunk[] | undefined = [];
        let bytes = 0;
        let count = 0;
        try {
          for await (const h of source) {
            if (all !== undefined) {
              bytes += estimateHunksBytes([h]);
              if (bytes > this.#cache.maxBytes) all = undefined;
              else all.push(h);
            }
            count++;
            await push(h);
            if (signal.aborted) break;
          }
        } finally {
          if (signal.aborted) source.cancel();
        }
        if (signal.aborted) return err(abortReason(signal));
        const done = await source.completion;
        if (!done.ok) return done;
        if (all !== undefined) this.#cache.set(key, repo.id, all);
        return ok({ count, partial: false });
      },
      o?.signal === undefined ? {} : { signal: o.signal },
    );
  }
}
