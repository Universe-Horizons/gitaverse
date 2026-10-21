/**
 * Makes sure a repository has a commit-graph (topo-order graph walks need it to be fast,
 * architecture.md §7 step 2), writing one in the background when missing.
 */
import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import { engineHas } from '@git-averse/ports';

import type { RepositorySession } from './repository-session.js';

/** What {@link CommitGraphMaintenance.ensure} needs from a session. */
export type MaintainedSession = Pick<
  RepositorySession,
  'id' | 'info' | 'engine' | 'lock' | 'logger'
>;

/** Outcome of {@link CommitGraphMaintenance.ensure}. */
export type CommitGraphState = 'present' | 'scheduled' | 'unsupported';

/**
 * Checks for a commit-graph and, when missing, writes one (`commit-graph write --reachable
 * --changed-paths`) in the background under the session's write lock with touches
 * `['objects']`, so the graph service learns about it through `repo.changed`.
 *
 * At most one write per session runs at a time (single-flight); `ensure` returns `'scheduled'`
 * while it runs. Shallow repositories and engines without `MaintenancePort` are
 * `'unsupported'` (git ignores the commit-graph in shallow repositories).
 */
export class CommitGraphMaintenance {
  /** Scheduling class of the background write. */
  readonly priority: 'maintenance';
  readonly #inFlight = new Map<string, Promise<void>>();

  constructor(executorPriority: 'maintenance' = 'maintenance') {
    this.priority = executorPriority;
  }

  /**
   * @returns `'present'` when a commit-graph exists, `'scheduled'` when a write was started (or
   *   is already running), `'unsupported'` as described above; Err from
   *   `MaintenancePort.hasCommitGraph` (e.g. `Cancelled`).
   */
  async ensure(session: MaintainedSession, o?: CallOptions): AsyncResult<CommitGraphState> {
    const { engine, info } = session;
    if (info.isShallow || !engineHas(engine, 'maintenance')) return ok('unsupported');
    if (this.#inFlight.has(session.id)) return ok('scheduled');
    const port = engine.maintenance;
    const has = await port.hasCommitGraph(info, o);
    if (!has.ok) return has;
    if (has.value.present) return ok('present');
    if (this.#inFlight.has(session.id)) return ok('scheduled');
    const run = session.lock
      .write(
        (signal) =>
          port.writeCommitGraph(info, { changedPaths: true }, { signal, priority: this.priority }),
        {
          touches: ['objects'],
          priority: this.priority,
        },
      )
      .then((r) => {
        if (!r.ok) {
          session.logger.warn('commit-graph write failed', { code: r.error.code });
        }
      })
      .catch((e: unknown) => {
        session.logger.error('commit-graph write threw', { error: e });
      })
      .finally(() => {
        this.#inFlight.delete(session.id);
      });
    this.#inFlight.set(session.id, run);
    return ok('scheduled');
  }

  /** Resolves when every background write started so far has finished (for hosts and tests). */
  async whenIdle(): Promise<void> {
    while (this.#inFlight.size > 0) await Promise.all([...this.#inFlight.values()]);
  }
}
