/** The "rewrites published commits" warning of amend and reset (F-044). */
import type { Oid } from '@git-averse/domain';
import { ok, type AsyncResult } from '@git-averse/kernel';

import type { CommandContext, Warning } from '../../commands/index.js';
import type { PublishedStateService } from '../../queries/index.js';

import { warning } from './support.js';

/**
 * A warning when one of `oids` is reachable from a remote-tracking branch. A failing check is
 * not fatal (the command may still run): it is logged and yields no warning; cancellation is
 * returned.
 */
export async function publishedWarnings(
  ctx: CommandContext,
  published: PublishedStateService,
  oids: readonly Oid[],
  code: string,
  fallback: string,
): AsyncResult<readonly Warning[]> {
  if (oids.length === 0) return ok([]);
  const r = await published.isPublished(ctx.session, oids, { signal: ctx.signal });
  if (!r.ok) {
    if (r.error.code === 'Cancelled' || r.error.code === 'Timeout') return r;
    ctx.logger.debug('published check failed', { code: r.error.code });
    return ok([]);
  }
  const hits = oids.filter((oid) => r.value.get(oid) === true);
  return ok(hits.length === 0 ? [] : [warning(code, fallback, { commits: hits.join(',') })]);
}
