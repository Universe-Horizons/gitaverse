/**
 * `CommitSearchService`: full-history commit search in the backend (F-025): message, author,
 * object id prefix, content (`-S`/`-G`), paths and dates.
 */
import type { CommitSummary } from '@git-averse/domain';
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type TimerSource,
} from '@git-averse/kernel';
import type { CommitQuery } from '@git-averse/ports';

import { invalidArgument, scoped } from './internal/call.js';
import {
  decodeCursor,
  encodeCursor,
  invalidCursor,
  pageSize,
  parseCount,
} from './internal/cursor.js';
import { collect } from './internal/stream.js';
import type { QuerySession } from './session-view.js';
import type { Page, QueryServiceDeps } from './types.js';

/** Default and maximum page sizes of {@link CommitSearchService.search}. */
export const commitSearchPageSize = { default: 100, max: 1000 } as const;

const cursorTag = 'cs1';

/**
 * Searches commits with a {@link CommitQuery} (Specification) and pages the matches, newest
 * first.
 *
 * Paging uses `limit`/`skip` of the query (any given in `q` are replaced). The cursor records
 * the `refs` and `head` generations of the first page: when refs moved since, the next page
 * would not continue the same walk, so it fails with `Stale` (retryable: start over).
 */
export class CommitSearchService {
  readonly #clock: TimerSource | undefined;

  constructor(deps: QueryServiceDeps = {}) {
    this.#clock = deps.clock;
  }

  /**
   * One page of matching commits.
   *
   * @returns Err with `InvalidArgument` for a malformed query (`shaPrefix` not hexadecimal,
   *   empty pickaxe text, `since > until`), cursor or page size; `Stale` when refs changed since
   *   the cursor was issued; engine errors; `Cancelled`/`Timeout`.
   */
  search(
    session: QuerySession,
    q: CommitQuery,
    cursor?: string,
    limit?: number,
    o?: CallOptions,
  ): AsyncResult<Page<CommitSummary>> {
    return scoped(o, this.#clock, 'interactive', async (scope) => {
      const size = pageSize(limit, commitSearchPageSize.default, commitSearchPageSize.max);
      if (!size.ok) return size;
      const bad = validateQuery(q);
      if (bad !== undefined) return bad;
      const g = session.generations.current();
      const gens = `${String(g.refs)}-${String(g.head)}`;
      let skip = 0;
      if (cursor !== undefined) {
        const parts = decodeCursor(cursor, cursorTag, 2);
        if (!parts.ok) return parts;
        const [cursorGens = '', count = ''] = parts.value;
        const n = parseCount(count);
        if (n === undefined) return invalidCursor();
        if (cursorGens !== gens) {
          return err(
            AppError.create({
              code: 'Stale',
              message: {
                key: 'error.search.stale',
                fallback: 'The branches changed since the search started; search again.',
              },
            }),
          );
        }
        skip = n;
      }
      const query: CommitQuery = { ...q, limit: size.value + 1, skip };
      const stream = session.engine.log.search(session.info, query, scope.options);
      const items = await collect(stream, size.value + 1, scope.signal);
      if (!items.ok) return items;
      if (items.value.length <= size.value) return ok({ items: items.value });
      return ok({
        items: items.value.slice(0, size.value),
        next: encodeCursor(cursorTag, [gens, skip + size.value]),
      });
    });
  }
}

function validateQuery(q: CommitQuery): ReturnType<typeof invalidArgument> | undefined {
  if (q.shaPrefix !== undefined && !/^[0-9a-fA-F]{1,64}$/.test(q.shaPrefix)) {
    return invalidArgument('error.search.shaPrefix', 'A commit id prefix must be hexadecimal.');
  }
  if (q.pickaxe?.text === '') {
    return invalidArgument('error.search.pickaxe', 'The content to search for is empty.');
  }
  if (q.since !== undefined && q.until !== undefined && q.since > q.until) {
    return invalidArgument('error.search.dates', 'The start date is after the end date.');
  }
  return undefined;
}
