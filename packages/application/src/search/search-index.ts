/**
 * `SearchIndex`: the in-memory fuzzy index behind the command palette (F-134).
 */
import type { RepoId } from '@git-averse/domain';
import {
  AppError,
  abortReason,
  err,
  invariant,
  linkSignals,
  ok,
  singleFlight,
  timeoutSignal,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Release,
  type TimerSource,
} from '@git-averse/kernel';

import { foldText, fuzzyMatch, queryTokens, type MatchRange } from './fuzzy.js';
import type { Spec } from './spec.js';
import {
  searchKinds,
  type SearchEntry,
  type SearchHit,
  type SearchKind,
  type SearchProvider,
  type SearchQueryOptions,
  type SearchSession,
} from './types.js';

/** Default and maximum number of hits of one query. */
export const searchLimit = { default: 50, max: 1000 } as const;

/** Score subtracted from a token that only matches the detail or keywords, not the label. */
const auxPenalty = 20;

const kindRank: ReadonlyMap<SearchKind, number> = new Map(searchKinds.map((k, i) => [k, i]));

/** Construction options of {@link SearchIndex}. */
export interface SearchIndexOptions {
  /** Providers registered from the start (see also {@link SearchIndex.register}). */
  readonly providers?: readonly SearchProvider[];
  /** Turns `CallOptions.timeoutMs` of `rebuild` into one deadline. */
  readonly clock?: TimerSource;
  readonly logger?: Logger;
  /** Most entries kept per provider and repository (default 1 000 000); the rest is dropped. */
  readonly maxEntriesPerSegment?: number;
}

/** A provider that failed during a {@link SearchIndex.rebuild}; its previous entries are kept. */
export interface ProviderFailure {
  readonly provider: string;
  readonly error: AppError;
}

/** The outcome of {@link SearchIndex.rebuild}. */
export interface RebuildReport {
  /** Entries of the refreshed providers after the rebuild. */
  readonly entries: number;
  readonly failures: readonly ProviderFailure[];
}

interface Stored {
  readonly entry: SearchEntry;
  readonly folded: string;
  readonly aux: string;
  readonly auxFolded: string;
}

interface Segment {
  readonly provider: SearchProvider;
  readonly repo: RepoId | undefined;
  readonly items: readonly Stored[];
}

interface Job {
  readonly key: string;
  readonly provider: SearchProvider;
  readonly session: SearchSession | undefined;
}

interface Registered {
  readonly provider: SearchProvider;
  subscription: Release | undefined;
}

interface Candidate {
  readonly stored: Stored;
  readonly score: number;
  readonly ranges: readonly MatchRange[];
}

function compareText(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

/**
 * Orders candidates: higher score first, then kind order, shorter label, label, id and
 * repository, so equal scores never depend on insertion order (deterministic ranking).
 */
function compareCandidates(a: Candidate, b: Candidate, scored: boolean): number {
  const x = a.stored.entry;
  const y = b.stored.entry;
  if (scored && a.score !== b.score) return b.score - a.score;
  const k = (kindRank.get(x.kind) ?? 0) - (kindRank.get(y.kind) ?? 0);
  if (k !== 0) return k;
  if (scored && x.label.length !== y.label.length) return x.label.length - y.label.length;
  return (
    compareText(x.label, y.label) ||
    compareText(x.id, y.id) ||
    compareText(x.repo ?? '', y.repo ?? '')
  );
}

function store(raw: SearchEntry): Stored {
  // Labels and search words are compared in NFC (file names from some file systems are NFD).
  const entry: SearchEntry = { ...raw, label: raw.label.normalize('NFC') };
  const aux = [entry.detail ?? '', ...(entry.keywords ?? [])]
    .filter((s) => s !== '')
    .join(' ')
    .normalize('NFC');
  return {
    entry,
    folded: foldText(entry.label),
    aux,
    auxFolded: aux === '' ? '' : foldText(aux),
  };
}

function internal(provider: string, cause: unknown): AppError {
  return AppError.create({
    code: 'Internal',
    message: {
      key: 'error.search.provider',
      fallback: 'A search source failed unexpectedly.',
      params: { provider },
    },
    cause,
  });
}

/**
 * A fuzzy index over what the command palette offers: branches, tags, files, commands,
 * repositories, worktrees, profiles and settings.
 *
 * - **Registry**: entries come from {@link SearchProvider}s (`register`). Global providers list
 *   once and report changes through `subscribe`; repository providers list per session and are
 *   refreshed incrementally when `repo.changed` reports one of their `areas` (the session must
 *   be known to the index: `rebuild(session)` or `attach(session)`).
 * - **Specification**: `query` takes a `where` filter built from the combinators of `spec.ts`.
 * - Refreshes of one provider and session never overlap: a change that arrives during a refresh
 *   triggers exactly one more run after it (so the last state always wins). A failing provider
 *   keeps its previous entries; other providers are unaffected.
 * - `query` is synchronous, reads the current entries and ranks deterministically.
 */
export class SearchIndex {
  readonly #clock: TimerSource | undefined;
  readonly #logger: Logger | undefined;
  readonly #maxEntries: number;
  readonly #providers = new Map<string, Registered>();
  readonly #segments = new Map<string, Segment>();
  readonly #sessions = new Map<RepoId, { session: SearchSession; release: Release }>();
  readonly #dirty = new Set<string>();
  readonly #background = new Set<Promise<unknown>>();
  readonly #refresh: (job: Job, o?: CallOptions) => AsyncResult<number>;
  /** Aborted by `dispose`: cancels background listings. */
  readonly #life = new AbortController();
  #disposed = false;

  constructor(opts: SearchIndexOptions = {}) {
    this.#clock = opts.clock;
    this.#logger = opts.logger;
    this.#maxEntries = Math.max(1, opts.maxEntriesPerSegment ?? 1_000_000);
    this.#refresh = singleFlight(
      (job, signal) => this.#run(job, signal),
      (job) => job.key,
    );
    for (const p of opts.providers ?? []) this.register(p);
  }

  /** Number of indexed entries. */
  get size(): number {
    let n = 0;
    for (const s of this.#segments.values()) n += s.items.length;
    return n;
  }

  /** Number of indexed entries of `kind`. */
  sizeOf(kind: SearchKind): number {
    let n = 0;
    for (const s of this.#segments.values()) if (s.provider.kind === kind) n += s.items.length;
    return n;
  }

  /**
   * Adds a provider. A global provider is listed in the background right away and again
   * whenever its `subscribe` callback fires. The returned `Release` removes the provider and
   * its entries (idempotent).
   *
   * Registering a second provider with the same name is a defect (it throws).
   */
  register(provider: SearchProvider): Release {
    invariant(!this.#providers.has(provider.name), `search provider ${provider.name} exists`);
    const reg: Registered = { provider, subscription: undefined };
    this.#providers.set(provider.name, reg);
    if (provider.scope === 'global') {
      const job: Job = { key: segmentKey(provider, undefined), provider, session: undefined };
      if (provider.subscribe !== undefined) {
        reg.subscription = provider.subscribe(() => {
          this.#trigger(job);
        });
      }
      this.#trigger(job);
    } else {
      for (const { session } of this.#sessions.values()) {
        this.#trigger({ key: segmentKey(provider, session.id), provider, session });
      }
    }
    return {
      release: () => {
        if (this.#providers.get(provider.name) !== reg) return;
        this.#providers.delete(provider.name);
        reg.subscription?.release();
        for (const [k, s] of this.#segments) if (s.provider === provider) this.#segments.delete(k);
      },
    };
  }

  /**
   * Refreshes the global providers and, with `session`, that session's repository providers
   * (and keeps the session up to date from then on, see {@link attach}). Providers are listed
   * in parallel; one that fails keeps its previous entries and is reported.
   *
   * @returns Err with `Cancelled`/`Timeout` from `o` (entries refreshed before stay);
   *   otherwise a report with the failed providers.
   */
  async rebuild(session?: SearchSession, o?: CallOptions): AsyncResult<RebuildReport> {
    if (o?.signal?.aborted === true) return err(abortReason(o.signal));
    if (session !== undefined) this.attach(session);
    const deadline =
      o?.timeoutMs !== undefined && this.#clock !== undefined
        ? timeoutSignal(this.#clock, o.timeoutMs)
        : undefined;
    const link = linkSignals(o?.signal, deadline?.signal);
    try {
      const jobs = this.#jobs(session);
      const results = await Promise.all(
        jobs.map(async (job) => {
          // A rebuild asks for a fresh listing: changes seen before it must be included.
          this.#dirty.add(job.key);
          return { job, result: await this.#refreshSettled(job, { signal: link.signal }) };
        }),
      );
      if (link.signal.aborted) return err(abortReason(link.signal));
      const failures: ProviderFailure[] = [];
      let entries = 0;
      for (const { job, result } of results) {
        if (result.ok) entries += result.value;
        else failures.push({ provider: job.provider.name, error: result.error });
      }
      return ok({ entries, failures });
    } finally {
      link.release();
      deadline?.release();
    }
  }

  /**
   * Keeps `session`'s repository entries current: its `repo.changed` events refresh the
   * providers whose `areas` they touch. Entries are not listed until {@link rebuild}. Idempotent
   * per session id; the `Release` stops following (entries stay, see {@link forget}).
   */
  attach(session: SearchSession): Release {
    const known = this.#sessions.get(session.id);
    if (known?.session === session) return known.release;
    known?.release.release();
    const sub = session.events.on('repo.changed', (e) => {
      for (const { provider } of this.#providers.values()) {
        if (provider.scope !== 'repo') continue;
        if (provider.areas !== undefined && !provider.areas.some((a) => e.areas.includes(a))) {
          continue;
        }
        this.#trigger({ key: segmentKey(provider, session.id), provider, session });
      }
    });
    const entry = {
      session,
      release: {
        release: () => {
          sub.release();
          if (this.#sessions.get(session.id)?.release === entry.release) {
            this.#sessions.delete(session.id);
          }
        },
      },
    };
    this.#sessions.set(session.id, entry);
    return entry.release;
  }

  /** Stops following a repository and drops its entries (call when its session closes). */
  forget(id: RepoId): void {
    this.#sessions.get(id)?.release.release();
    for (const [k, s] of this.#segments) if (s.repo === id) this.#segments.delete(k);
  }

  /** Resolves when no background refresh is running (for hosts and tests). */
  async whenIdle(): Promise<void> {
    while (this.#background.size > 0) await Promise.allSettled([...this.#background]);
  }

  /** Stops following sessions and providers and drops all entries. Idempotent. */
  dispose(): void {
    this.#disposed = true;
    this.#life.abort();
    for (const { release } of [...this.#sessions.values()]) release.release();
    for (const reg of this.#providers.values()) reg.subscription?.release();
    this.#providers.clear();
    this.#segments.clear();
  }

  /**
   * Fuzzy search. `text` is split at white space; every word must match (in the label, or with
   * a penalty in the detail and keywords), case-insensitively. An empty `text` lists entries in
   * kind then alphabetical order. Hits are ordered by score, then kind, label length, label,
   * id: the same index and query always give the same list.
   */
  query(text: string, o: SearchQueryOptions = {}): readonly SearchHit[] {
    const asked = o.limit === undefined || Number.isNaN(o.limit) ? searchLimit.default : o.limit;
    const limit = Math.max(1, Math.min(Math.trunc(asked), searchLimit.max));
    const tokens = queryTokens(text);
    const scored = tokens.length > 0;
    const kinds = o.kinds === undefined ? undefined : new Set<SearchKind>(o.kinds);
    const where: Spec<SearchEntry> | undefined = o.where;
    const best: Candidate[] = [];
    for (const seg of this.#segments.values()) {
      if (kinds !== undefined && !kinds.has(seg.provider.kind)) continue;
      if (seg.repo !== undefined && o.repo !== undefined && seg.repo !== o.repo) continue;
      for (const stored of seg.items) {
        if (where !== undefined && !where.isSatisfiedBy(stored.entry)) continue;
        const m = scored ? matchStored(stored, tokens, false) : { score: 0, ranges: [] };
        if (m === undefined) continue;
        const candidate: Candidate = { stored, score: m.score, ranges: m.ranges };
        const worst = best[limit - 1];
        if (worst !== undefined && compareCandidates(candidate, worst, scored) >= 0) continue;
        let lo = 0;
        let hi = best.length;
        while (lo < hi) {
          const mid = (lo + hi) >>> 1;
          const at = best[mid];
          if (at !== undefined && compareCandidates(at, candidate, scored) <= 0) lo = mid + 1;
          else hi = mid;
        }
        best.splice(lo, 0, candidate);
        if (best.length > limit) best.pop();
      }
    }
    // Ranges are computed only for the hits that are returned.
    return best.map((c) => ({
      ...c.stored.entry,
      score: c.score,
      ranges: scored ? (matchStored(c.stored, tokens, true)?.ranges ?? []) : [],
    }));
  }

  // --- refresh -------------------------------------------------------------------------------

  #jobs(session: SearchSession | undefined): Job[] {
    const jobs: Job[] = [];
    for (const { provider } of this.#providers.values()) {
      if (provider.scope === 'global') {
        jobs.push({ key: segmentKey(provider, undefined), provider, session: undefined });
      } else if (session !== undefined) {
        jobs.push({ key: segmentKey(provider, session.id), provider, session });
      }
    }
    return jobs;
  }

  /** Marks the segment stale and refreshes it in the background (errors are logged). */
  #trigger(job: Job): void {
    if (this.#disposed) return;
    this.#dirty.add(job.key);
    const p = this.#refreshSettled(job, { signal: this.#life.signal }).then(
      (r) => {
        if (!r.ok && r.error.code !== 'Cancelled') {
          this.#logger?.warn('search refresh failed', {
            provider: job.provider.name,
            code: r.error.code,
          });
        }
      },
      (e: unknown) => {
        this.#logger?.error('search refresh rejected', { provider: job.provider.name, error: e });
      },
    );
    this.#background.add(p);
    void p.finally(() => this.#background.delete(p));
  }

  /**
   * Refreshes and, when a change slipped in as the shared run was finishing, once more (the
   * run only re-checks the dirty flag before it settles).
   */
  async #refreshSettled(job: Job, o?: CallOptions): AsyncResult<number> {
    for (;;) {
      const r = await this.#refresh(job, o);
      if (!r.ok || !this.#dirty.has(job.key) || this.#disposed || o?.signal?.aborted === true) {
        return r;
      }
    }
  }

  async #run(job: Job, signal: AbortSignal): AsyncResult<number> {
    let count = 0;
    do {
      this.#dirty.delete(job.key);
      let listed;
      try {
        listed = await job.provider.list(job.session, { signal, priority: 'background' });
      } catch (e: unknown) {
        this.#logger?.error('search provider threw', { provider: job.provider.name, error: e });
        return err(internal(job.provider.name, e));
      }
      if (signal.aborted) return err(abortReason(signal));
      if (!listed.ok) return listed;
      count = this.#apply(job, listed.value);
    } while (this.#dirty.has(job.key) && !this.#disposed);
    return ok(count);
  }

  #apply(job: Job, entries: readonly SearchEntry[]): number {
    const current = this.#providers.get(job.provider.name);
    if (current?.provider !== job.provider || this.#disposed) return 0;
    if (job.session !== undefined && this.#sessions.get(job.session.id)?.session !== job.session) {
      return 0;
    }
    const seen = new Set<string>();
    const items: Stored[] = [];
    for (const e of entries) {
      if (items.length >= this.#maxEntries) {
        this.#logger?.warn('search segment truncated', { provider: job.provider.name });
        break;
      }
      const key = e.id;
      if (seen.has(key)) continue;
      seen.add(key);
      // A provider's entries carry its kind and, for repository scope, the session's id.
      items.push(
        store(
          job.session === undefined
            ? { ...e, kind: job.provider.kind }
            : { ...e, kind: job.provider.kind, repo: job.session.id },
        ),
      );
    }
    this.#segments.set(job.key, { provider: job.provider, repo: job.session?.id, items });
    return items.length;
  }
}

function segmentKey(provider: SearchProvider, repo: RepoId | undefined): string {
  return repo === undefined ? `g|${provider.name}` : `r|${provider.name}|${repo}`;
}

function matchStored(
  s: Stored,
  tokens: readonly { readonly raw: string; readonly folded: string }[],
  withRanges: boolean,
): { score: number; ranges: readonly MatchRange[] } | undefined {
  const whole = fuzzyMatch(s.entry.label, tokens, s.folded, withRanges);
  if (whole !== undefined) return whole;
  if (s.aux === '') return undefined;
  // Tokens may be split between label and aux: label hits keep ranges, aux hits are penalised.
  let score = 0;
  const ranges: MatchRange[] = [];
  for (const t of tokens) {
    const inLabel = fuzzyMatch(s.entry.label, [t], s.folded, withRanges);
    if (inLabel !== undefined) {
      score += inLabel.score;
      ranges.push(...inLabel.ranges);
      continue;
    }
    const inAux = fuzzyMatch(s.aux, [t], s.auxFolded, false);
    if (inAux === undefined) return undefined;
    score += inAux.score - auxPenalty;
  }
  return { score, ranges: mergeRanges(ranges) };
}

function mergeRanges(ranges: readonly MatchRange[]): MatchRange[] {
  const sorted = [...ranges].sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  const out: [number, number][] = [];
  for (const [s, e] of sorted) {
    const last = out[out.length - 1];
    if (last !== undefined && s <= last[1]) last[1] = Math.max(last[1], e);
    else out.push([s, e]);
  }
  return out;
}
