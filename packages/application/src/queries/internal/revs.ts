/**
 * Revision helpers: resolving HEAD and names to object ids under a snapshot read.
 */
import { parseRevspec, type Oid, type Revspec } from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';

import type { QuerySession } from '../session-view.js';

import { invalidArgument } from './call.js';

/** A revision naming exactly `oid` (validated: hex object ids are valid revisions). */
export function oidRevspec(oid: string): Result<Revspec> {
  if (!/^[0-9a-f]{40}([0-9a-f]{24})?$/.test(oid)) {
    return invalidArgument('error.query.objectId', 'Not a full object id: {oid}.', { oid });
  }
  return parseRevspec(oid);
}

/**
 * HEAD's commit id under a snapshot read, `undefined` on an unborn branch.
 *
 * @returns engine errors; `Cancelled`/`Timeout` while waiting for the lock.
 */
export function resolveHead(session: QuerySession, o: CallOptions): AsyncResult<Oid | undefined> {
  return session.lock.snapshotRead(async (signal) => {
    const head = await session.engine.discovery.head(session.info, { ...o, signal });
    if (!head.ok) return head;
    return ok(head.value.kind === 'unborn' ? undefined : head.value.oid);
  }, o);
}

/**
 * Resolves `rev` to a commit id under a snapshot read (no-op for a full object id).
 *
 * @returns Err with `UnknownRevision` when it does not resolve.
 */
export function resolveRev(session: QuerySession, rev: Revspec, o: CallOptions): AsyncResult<Oid> {
  return session.lock.snapshotRead(
    (signal) => session.engine.log.revParse(session.info, rev, { ...o, signal }),
    o,
  );
}
