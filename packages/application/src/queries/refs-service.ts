/**
 * `RefsService`: the grouped ref list of the left panel (F-022 branches, F-023 tags, F-024
 * stashes) with lazy enrichment of the expensive fields.
 */
import {
  refKind,
  shortRef,
  type ChangeArea,
  type Generations,
  type HeadState,
  type Ref,
  type RefName,
  type StashRef,
  type TagAnnotation,
  type AheadBehind,
} from '@git-averse/domain';
import {
  Lru,
  ok,
  singleFlight,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type TimerSource,
} from '@git-averse/kernel';
import type { RefEnrichField } from '@git-averse/ports';

import { mapLimit, scoped, tokenOf } from './internal/call.js';
import type { QuerySession } from './session-view.js';
import type { QueryServiceDeps } from './types.js';

/** Remote branches of one remote (`refs/remotes/<remote>/...`). */
export interface RemoteRefGroup {
  readonly remote: string;
  readonly refs: readonly Ref[];
}

/** Counts shown next to the left panel's sections. */
export interface RefsCounts {
  readonly local: number;
  readonly remote: number;
  readonly tags: number;
  readonly stashes: number;
}

/**
 * The refs of a repository grouped for the left panel. Branches, remote branches and tags keep
 * the engine's order (`for-each-ref`, by name); remote `HEAD` symbolic refs, notes and other
 * namespaces are left out. Fields loaded by {@link RefsService.enrichVisible} are filled in.
 */
export interface RefsView {
  readonly head: HeadState;
  readonly local: readonly Ref[];
  readonly remotes: readonly RemoteRefGroup[];
  readonly tags: readonly Ref[];
  readonly stashes: readonly StashRef[];
  readonly counts: RefsCounts;
  /** Generations of the areas the view was read at (`refs`, `head`, `stash`). */
  readonly generations: Pick<Generations, 'refs' | 'head' | 'stash'>;
}

/** Areas a {@link RefsView} depends on. */
export const refsViewAreas: readonly ChangeArea[] = ['refs', 'head', 'stash'];

/** Refs per `RefsPort.enrich` call. */
const enrichChunk = 100;
/** Remembered enrichments per session (by ref, object and HEAD). */
const enrichedMax = 4096;

interface Enrichment {
  readonly annotation?: TagAnnotation;
  readonly aheadBehindHead?: AheadBehind;
}

interface SessionState {
  view: { readonly value: RefsView; readonly generations: Generations } | undefined;
  readonly enriched: Lru<string, Enrichment>;
}

function enrichKey(ref: Ref, head: HeadState): string {
  // Annotations depend on the tag object only; ahead/behind also on HEAD.
  return `${ref.name}\0${ref.oid}\0${ref.objectType === 'tag' ? '' : (head.oid ?? '')}`;
}

function remoteOf(name: RefName): string {
  const short = shortRef(name);
  const slash = short.indexOf('/');
  return slash < 0 ? short : short.slice(0, slash);
}

/**
 * Lists refs grouped for display (Read model, Facade) and loads expensive ref fields lazily.
 *
 * - `list` reads refs (through `SessionCaches.refs`), HEAD and stashes under a snapshot read,
 *   caches the view per session by the `refs`/`head`/`stash` generations (compare-and-set: a
 *   read that raced with a change is not stored) and shares concurrent identical reads
 *   (single-flight with subscriber-counted abort).
 * - `enrichVisible` fills tag annotations and ahead/behind against HEAD for the refs the UI
 *   shows, at `'background'` priority; later `list` calls include them.
 */
export class RefsService {
  readonly #clock: TimerSource | undefined;
  readonly #logger: Logger | undefined;
  readonly #state = new WeakMap<QuerySession, SessionState>();
  readonly #flight: (
    arg: { readonly session: QuerySession; readonly options: CallOptions },
    o?: CallOptions,
  ) => AsyncResult<RefsView>;

  constructor(deps: QueryServiceDeps = {}) {
    this.#clock = deps.clock;
    this.#logger = deps.logger;
    this.#flight = singleFlight(
      (arg, signal) => this.#load(arg.session, { ...arg.options, signal }),
      (arg) =>
        `${String(tokenOf(arg.session))}|${generationKey(arg.session.generations.current())}`,
    );
  }

  /**
   * The grouped refs of `session`.
   *
   * @returns Err from the engine (`NotARepository`, `GitFailed`, ...), `Cancelled`/`Timeout`
   *   from `o`.
   */
  list(session: QuerySession, o?: CallOptions): AsyncResult<RefsView> {
    return scoped(o, this.#clock, 'interactive', async (scope) => {
      const state = this.#stateOf(session);
      const cached = state.view;
      if (
        cached !== undefined &&
        !session.generations.changedSince(cached.generations, refsViewAreas)
      ) {
        return ok(cached.value);
      }
      const { signal, ...rest } = scope.options;
      return this.#flight({ session, options: rest }, signal === undefined ? {} : { signal });
    });
  }

  /**
   * Loads tag annotations (annotated tags) and ahead/behind counts against HEAD (branches and
   * remote branches) for `refs`. Unknown refs and lightweight tags are skipped; refs already
   * enriched for their current object and HEAD are not asked again.
   *
   * @returns Err from the engine or `Cancelled`; enrichments loaded before the failure are kept.
   */
  enrichVisible(
    session: QuerySession,
    refs: readonly RefName[],
    o?: CallOptions,
  ): AsyncResult<void> {
    return scoped(o, this.#clock, 'background', async (scope) => {
      const listed = await this.list(session, scope.options);
      if (!listed.ok) return listed;
      const view = listed.value;
      const state = this.#stateOf(session);
      const byName = new Map<string, Ref>();
      for (const r of allRefs(view)) byName.set(r.name, r);
      const annotations: RefName[] = [];
      const counts: RefName[] = [];
      for (const name of new Set(refs)) {
        const ref = byName.get(name);
        if (ref === undefined) continue;
        if (state.enriched.has(enrichKey(ref, view.head))) continue;
        const kind = refKind(ref.name);
        if (kind === 'tag') {
          if (ref.objectType === 'tag') annotations.push(ref.name);
        } else if (view.head.oid !== undefined) {
          counts.push(ref.name);
        }
      }
      const jobs: { readonly names: readonly RefName[]; readonly field: RefEnrichField }[] = [];
      for (let i = 0; i < annotations.length; i += enrichChunk) {
        jobs.push({ names: annotations.slice(i, i + enrichChunk), field: 'annotation' });
      }
      for (let i = 0; i < counts.length; i += enrichChunk) {
        jobs.push({ names: counts.slice(i, i + enrichChunk), field: 'aheadBehindHead' });
      }
      if (jobs.length === 0) return ok(undefined);
      const done = await mapLimit(jobs, 2, async (job) => {
        const r = await session.engine.refs.enrich(
          session.info,
          job.names,
          [job.field],
          scope.options,
        );
        if (!r.ok) return r;
        for (const ref of r.value) {
          const entry: Enrichment =
            job.field === 'annotation'
              ? ref.annotation === undefined
                ? {}
                : { annotation: ref.annotation }
              : ref.aheadBehindHead === undefined
                ? {}
                : { aheadBehindHead: ref.aheadBehindHead };
          const prior = state.enriched.peek(enrichKey(ref, view.head)) ?? {};
          state.enriched.set(enrichKey(ref, view.head), { ...prior, ...entry });
        }
        return ok(undefined);
      });
      // Re-derive the cached view so the next `list` returns the new fields.
      if (state.view?.value === view) {
        state.view = {
          value: applyEnrichment(view, state.enriched),
          generations: state.view.generations,
        };
      }
      if (!done.ok) {
        this.#logger?.debug('ref enrichment failed', { code: done.error.code });
        return done;
      }
      return ok(undefined);
    });
  }

  /** Drops the cached view of `session` (tests and hosts; generations normally suffice). */
  invalidate(session: QuerySession): void {
    const state = this.#state.get(session);
    if (state !== undefined) state.view = undefined;
  }

  #stateOf(session: QuerySession): SessionState {
    let state = this.#state.get(session);
    if (state === undefined) {
      state = { view: undefined, enriched: new Lru<string, Enrichment>(enrichedMax) };
      this.#state.set(session, state);
    }
    return state;
  }

  async #load(session: QuerySession, o: CallOptions): AsyncResult<RefsView> {
    const { engine, info, caches, lock, generations } = session;
    const seen = generations.current();
    const read = await lock.snapshotRead(async (signal) => {
      const opts = { ...o, signal };
      const [refs, head, stashes] = await Promise.all([
        caches.load('refs', () => engine.refs.list(info, {}, opts)),
        engine.discovery.head(info, opts),
        engine.refs.stashes(info, opts),
      ]);
      if (!refs.ok) return refs;
      if (!head.ok) return head;
      if (!stashes.ok) return stashes;
      return ok({ refs: refs.value, head: head.value, stashes: stashes.value });
    }, o);
    if (!read.ok) return read;
    const state = this.#stateOf(session);
    const view = applyEnrichment(
      buildView(read.value.refs, read.value.head, read.value.stashes, seen),
      state.enriched,
    );
    if (!generations.changedSince(seen, refsViewAreas)) {
      const prior = state.view;
      // Never replace a view read at newer generations with an older one.
      if (prior === undefined || !isNewer(prior.generations, seen)) {
        state.view = { value: view, generations: seen };
      }
    }
    return ok(view);
  }
}

function generationKey(g: Generations): string {
  return `${String(g.refs)}.${String(g.head)}.${String(g.stash)}`;
}

function isNewer(a: Generations, b: Generations): boolean {
  return refsViewAreas.some((area) => a[area] > b[area]);
}

function allRefs(view: RefsView): Ref[] {
  return [...view.local, ...view.remotes.flatMap((g) => g.refs), ...view.tags];
}

/** Groups refs for display; exported for the graph service and tests. */
export function buildView(
  refs: readonly Ref[],
  head: HeadState,
  stashes: readonly StashRef[],
  generations: Generations,
): RefsView {
  const local: Ref[] = [];
  const tags: Ref[] = [];
  const remotes = new Map<string, Ref[]>();
  for (const ref of refs) {
    switch (refKind(ref.name)) {
      case 'branch':
        local.push(ref);
        break;
      case 'tag':
        tags.push(ref);
        break;
      case 'remoteBranch': {
        if (ref.name.endsWith('/HEAD')) break;
        const remote = remoteOf(ref.name);
        const list = remotes.get(remote);
        if (list === undefined) remotes.set(remote, [ref]);
        else list.push(ref);
        break;
      }
      case 'stash':
      case 'note':
      case 'internal':
      case 'other':
        break;
    }
  }
  const groups = [...remotes.entries()]
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
    .map(([remote, list]) => ({ remote, refs: list }));
  const sortedStashes = stashes.slice().sort((a, b) => a.index - b.index);
  return {
    head,
    local,
    remotes: groups,
    tags,
    stashes: sortedStashes,
    counts: {
      local: local.length,
      remote: groups.reduce((n, g) => n + g.refs.length, 0),
      tags: tags.length,
      stashes: sortedStashes.length,
    },
    generations: { refs: generations.refs, head: generations.head, stash: generations.stash },
  };
}

function applyEnrichment(view: RefsView, enriched: Lru<string, Enrichment>): RefsView {
  if (enriched.size === 0) return view;
  const apply = (ref: Ref): Ref => {
    const e = enriched.peek(enrichKey(ref, view.head));
    return e === undefined ? ref : { ...ref, ...e };
  };
  return {
    ...view,
    local: view.local.map(apply),
    remotes: view.remotes.map((g) => ({ remote: g.remote, refs: g.refs.map(apply) })),
    tags: view.tags.map(apply),
  };
}
