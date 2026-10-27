//! `CommitSearchService`: full-history commit search in the backend (F-025): message, author,
//! object id prefix, content (`-S`/`-G`), paths and dates. Port of
//! `queries/commit-search-service.ts`.

use std::sync::Arc;

use gitaverse_domain::CommitSummary;
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Priority, Result, TimerSource};
use gitaverse_ports::CommitQuery;

use crate::internal::call::{app_error, invalid_argument, scoped};
use crate::internal::cursor::{
    decode_cursor, encode_cursor, invalid_cursor, page_size, parse_count,
};
use crate::internal::stream::collect;
use crate::session_view::QuerySession;
use crate::types::{Page, PageSize, QueryServiceDeps};

/// Default and maximum page sizes of [`CommitSearchService::search`] (TS
/// `commitSearchPageSize`).
pub const COMMIT_SEARCH_PAGE_SIZE: PageSize = PageSize {
    default: 100,
    max: 1000,
};

const CURSOR_TAG: &str = "cs1";

/// Searches commits with a [`CommitQuery`] (Specification) and pages the matches, newest first.
///
/// Paging uses `limit`/`skip` of the query (any given in `q` are replaced). The cursor records
/// the `refs` and `head` generations of the first page: when refs moved since, the next page
/// would not continue the same walk, so it fails with `Stale` (retryable: start over).
pub struct CommitSearchService {
    clock: Option<Arc<dyn TimerSource>>,
}

impl std::fmt::Debug for CommitSearchService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommitSearchService")
            .finish_non_exhaustive()
    }
}

impl Default for CommitSearchService {
    fn default() -> Self {
        Self::new(QueryServiceDeps::default())
    }
}

impl CommitSearchService {
    /// A service with `deps`.
    pub fn new(deps: QueryServiceDeps) -> Self {
        Self { clock: deps.clock }
    }

    /// One page of matching commits.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a malformed query (`sha_prefix` not hexadecimal, empty pickaxe
    /// text, `since > until`), cursor or page size; `Stale` when refs changed since the cursor
    /// was issued; engine errors; `Cancelled`/`Timeout`.
    pub async fn search(
        &self,
        session: &QuerySession,
        q: &CommitQuery,
        cursor: Option<&str>,
        limit: Option<u32>,
        o: &CallOptions,
    ) -> Result<Page<CommitSummary>> {
        scoped(
            o,
            self.clock.as_ref(),
            Priority::Interactive,
            |scope| async move {
                let size = page_size(
                    limit,
                    COMMIT_SEARCH_PAGE_SIZE.default,
                    COMMIT_SEARCH_PAGE_SIZE.max,
                )?;
                validate_query(q)?;
                let g = session.generations.current();
                let gens = format!("{}-{}", g.refs, g.head);
                let mut skip = 0_u32;
                if let Some(cursor) = cursor {
                    let parts = decode_cursor(cursor, CURSOR_TAG, 2)?;
                    let (Some(cursor_gens), Some(count)) = (parts.first(), parts.get(1)) else {
                        return Err(invalid_cursor());
                    };
                    let n = parse_count(count).ok_or_else(invalid_cursor)?;
                    if *cursor_gens != gens {
                        return Err(app_error(
                            ErrorCode::Stale,
                            "error.search.stale",
                            "The branches changed since the search started; search again.",
                            &[],
                        ));
                    }
                    skip = u32::try_from(n).map_err(|_| invalid_cursor())?;
                }
                let query = CommitQuery {
                    limit: Some(size.saturating_add(1)),
                    skip: Some(skip),
                    ..q.clone()
                };
                let stream = session.engine.log.search(&session.info, &query, &scope);
                let want = usize::try_from(size)
                    .unwrap_or(usize::MAX)
                    .saturating_add(1);
                let mut items = collect(stream, want, &scope.cancel).await?;
                if items.len() < want {
                    return Ok(Page { items, next: None });
                }
                items.truncate(want - 1);
                let next =
                    encode_cursor(CURSOR_TAG, &[gens, skip.saturating_add(size).to_string()]);
                Ok(Page {
                    items,
                    next: Some(next),
                })
            },
        )
        .await
    }
}

fn validate_query(q: &CommitQuery) -> std::result::Result<(), AppError> {
    if let Some(prefix) = &q.sha_prefix
        && (prefix.is_empty()
            || prefix.len() > 64
            || !prefix.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(invalid_argument(
            "error.search.shaPrefix",
            "A commit id prefix must be hexadecimal.",
            &[],
        ));
    }
    if q.pickaxe.as_ref().is_some_and(|p| p.text.is_empty()) {
        return Err(invalid_argument(
            "error.search.pickaxe",
            "The content to search for is empty.",
            &[],
        ));
    }
    if let (Some(since), Some(until)) = (q.since, q.until)
        && since > until
    {
        return Err(invalid_argument(
            "error.search.dates",
            "The start date is after the end date.",
            &[],
        ));
    }
    Ok(())
}
