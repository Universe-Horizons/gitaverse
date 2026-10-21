/**
 * `FileHistoryService`: the commits that touched one file, following renames (F-033).
 */
import { type FileHistoryEntry, type RepoRelativePath } from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions, type TimerSource } from '@git-averse/kernel';

import { scoped } from './internal/call.js';
import {
  decodeCursor,
  encodeCursor,
  invalidCursor,
  pageSize,
  parseCount,
} from './internal/cursor.js';
import { oidRevspec, resolveHead } from './internal/revs.js';
import { collect } from './internal/stream.js';
import type { QuerySession } from './session-view.js';
import type { Page, QueryServiceDeps } from './types.js';

/** Default and maximum page sizes of {@link FileHistoryService.page}. */
export const fileHistoryPageSize = { default: 100, max: 1000 } as const;

const cursorTag = 'fh1';

/**
 * Pages through the history of a file (`git log --follow`), newest first.
 *
 * The first page pins HEAD's commit id in the cursor, so later pages continue the same walk even
 * when HEAD moves in between (a snapshot read: the lock is held only while HEAD is resolved).
 */
export class FileHistoryService {
  readonly #clock: TimerSource | undefined;

  constructor(deps: QueryServiceDeps = {}) {
    this.#clock = deps.clock;
  }

  /**
   * One page of `path`'s history, following renames. An unborn HEAD has no history (an empty
   * last page).
   *
   * @returns Err with `InvalidArgument` for a bad cursor or a page size outside
   *   `1..1000`; engine errors; `Cancelled`/`Timeout`.
   */
  page(
    session: QuerySession,
    path: RepoRelativePath,
    cursor?: string,
    limit?: number,
    o?: CallOptions,
  ): AsyncResult<Page<FileHistoryEntry>> {
    return scoped(o, this.#clock, 'interactive', async (scope) => {
      const size = pageSize(limit, fileHistoryPageSize.default, fileHistoryPageSize.max);
      if (!size.ok) return size;
      let start: string;
      let skip: number;
      if (cursor === undefined) {
        const head = await resolveHead(session, scope.options);
        if (!head.ok) return head;
        if (head.value === undefined) return ok({ items: [] });
        start = head.value;
        skip = 0;
      } else {
        const parts = decodeCursor(cursor, cursorTag, 2);
        if (!parts.ok) return parts;
        const [oid = '', count = ''] = parts.value;
        const n = parseCount(count);
        if (n === undefined) return invalidCursor();
        start = oid;
        skip = n;
      }
      const since = oidRevspec(start);
      if (!since.ok) return since;
      const stream = session.engine.history.history(
        session.info,
        path,
        { follow: true, limit: size.value + 1, skip, since: since.value },
        scope.options,
      );
      const items = await collect(stream, size.value + 1, scope.signal);
      if (!items.ok) return items;
      if (items.value.length <= size.value) return ok({ items: items.value });
      return ok({
        items: items.value.slice(0, size.value),
        next: encodeCursor(cursorTag, [start, skip + size.value]),
      });
    });
  }
}
