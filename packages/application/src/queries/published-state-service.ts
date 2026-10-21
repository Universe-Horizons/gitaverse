/**
 * `PublishedStateService`: whether commits are already on a remote (F-044: rewriting them needs
 * a force push).
 */
import type { Oid } from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions, type TimerSource } from '@git-averse/kernel';

import { mapLimit, scoped } from './internal/call.js';
import type { QuerySession } from './session-view.js';
import type { QueryServiceDeps } from './types.js';

/** `containingRefs` calls in flight per request. */
const concurrency = 4;
/** Cached answers per session before the cache is emptied (bounded memory). */
const maxAnswers = 10_000;

/**
 * Answers "is this commit published?" with `CommitLogPort.containingRefs(oid, 'remote')`: a
 * commit is published when at least one remote-tracking branch contains it.
 *
 * Answers are cached per session by the `refs` generation (remote-tracking refs move only with
 * it); commit ids are immutable, so an answer stays valid while refs are unchanged.
 */
export class PublishedStateService {
  readonly #clock: TimerSource | undefined;
  readonly #cache = new WeakMap<QuerySession, { refs: number; answers: Map<Oid, boolean> }>();

  constructor(deps: QueryServiceDeps = {}) {
    this.#clock = deps.clock;
  }

  /**
   * Published state of each distinct commit of `oids`.
   *
   * @returns a map with one entry per distinct oid; Err with `NotFound`/`UnknownRevision` for a
   *   commit that does not exist; engine errors; `Cancelled`/`Timeout`.
   */
  isPublished(
    session: QuerySession,
    oids: readonly Oid[],
    o?: CallOptions,
  ): AsyncResult<ReadonlyMap<Oid, boolean>> {
    return scoped(o, this.#clock, 'visible', async (scope) => {
      const refsGen = session.generations.current().refs;
      const cached = this.#cache.get(session);
      const entry = cached?.refs === refsGen ? cached : { refs: refsGen, answers: new Map() };
      if (entry !== cached) this.#cache.set(session, entry);
      const answers = entry.answers;
      const unique = [...new Set(oids)];
      const missing = unique.filter((oid) => !answers.has(oid));
      const found = await mapLimit(missing, concurrency, async (oid) => {
        const r = await session.engine.log.containingRefs(
          session.info,
          oid,
          'remote',
          scope.options,
        );
        return r.ok ? ok(r.value.length > 0) : r;
      });
      if (!found.ok) return found;
      // Store only when refs did not move while the answers were computed.
      const store = session.generations.current().refs === refsGen;
      const fresh = new Map<Oid, boolean>();
      if (answers.size + missing.length > maxAnswers) answers.clear();
      missing.forEach((oid, i) => {
        const published = found.value[i] === true;
        fresh.set(oid, published);
        if (store) answers.set(oid, published);
      });
      const out = new Map<Oid, boolean>();
      for (const oid of unique) out.set(oid, fresh.get(oid) ?? answers.get(oid) === true);
      return ok(out);
    });
  }
}
