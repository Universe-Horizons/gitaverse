/**
 * Short-lived repository sessions for bulk work. A workspace can list hundreds of repositories,
 * so background work opens a session, uses it and closes it again, unless the repository was
 * already open (a tab) or was taken over by the user meanwhile.
 *
 * The registry has no reference counting, so the workspace services keep their own leases per
 * registry and session id: a session that a bulk run, the WIP view and the Launchpad use at the
 * same time is closed only when the last of them is done, and only when one of them opened it.
 */
import { AppError, err, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';

import type {
  RepositoryRegistry,
  RepositorySession,
  SessionVisibility,
} from '../../session/index.js';

import { callOf } from './call.js';

/** What workspace services need from the `RepositoryRegistry`. */
export type SessionProvider = Pick<RepositoryRegistry, 'open' | 'close' | 'list'>;

/** Options of {@link withSession}. */
export interface WithSessionOptions extends CallOptions {
  /** Visibility the session is opened with (default `'background'`). */
  readonly visibility?: SessionVisibility;
  /** Leave a session this call opened open (default false). */
  readonly keepOpen?: boolean;
}

interface Lease {
  /** Calls currently using the session. */
  count: number;
  /** The session was opened by workspace work (not open before) and nobody asked to keep it. */
  owned: boolean;
  /** Visibility it was opened with; a change means the user took it over. */
  readonly visibility: SessionVisibility;
}

const leasesByProvider = new WeakMap<SessionProvider, Map<string, Lease>>();

function leasesOf(sessions: SessionProvider): Map<string, Lease> {
  let m = leasesByProvider.get(sessions);
  if (m === undefined) {
    m = new Map();
    leasesByProvider.set(sessions, m);
  }
  return m;
}

/**
 * Runs `fn` on the session of the repository at `path`.
 *
 * - A session that was open before (by anybody but workspace work) stays open.
 * - A session workspace work opened is closed once no workspace call uses it any more, unless a
 *   call asked for `keepOpen`, or somebody changed its visibility in the meantime (the user opened
 *   it in a tab: it is theirs now).
 *
 * @returns the error of opening the repository, else the result of `fn`.
 */
export async function withSession<T>(
  sessions: SessionProvider,
  path: string,
  o: WithSessionOptions,
  fn: (session: RepositorySession, opened: boolean) => Promise<Result<T>>,
): AsyncResult<T> {
  // Compared by session id after opening: the registry resolves symbolic links and sub-folders.
  const before = new Set(sessions.list().map((s) => s.id));
  const visibility = o.visibility ?? 'background';
  const opened = await sessions.open(path, { ...callOf(o), visibility });
  if (!opened.ok) return opened;
  const session = opened.value;
  const leases = leasesOf(sessions);
  let lease = leases.get(session.id);
  if (lease === undefined) {
    lease = { count: 0, owned: !before.has(session.id), visibility: session.visibility };
    leases.set(session.id, lease);
  }
  lease.count++;
  if (o.keepOpen === true) lease.owned = false;
  try {
    return await fn(session, !before.has(session.id));
  } catch (e: unknown) {
    // Services return Results; a throw is a defect, but the session must not leak.
    return err(
      AppError.create({
        code: 'Internal',
        message: { key: 'error.workspaces.unexpected', fallback: 'An unexpected error occurred.' },
        cause: e,
      }),
    );
  } finally {
    lease.count--;
    if (lease.count === 0) {
      leases.delete(session.id);
      if (lease.owned && session.visibility === lease.visibility) {
        await sessions.close(session.id);
      }
    }
  }
}
