//! `CommitSearchService`: full-history commit search in the backend (F-025): message, author,
//! object id prefix, content (`-S`/`-G`), paths and dates. Port of
//! `queries/commit-search-service.ts`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use futures_lite::StreamExt;
use futures_lite::future::or;
use gitaverse_app_session::GenerationClock;
use gitaverse_domain::CommitSummary;
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, Priority, Release, Result, ResultStream,
    TimerSource,
};
use gitaverse_ports::CommitQuery;

use crate::internal::call::{app_error, invalid_argument, lock, scoped};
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

const CURSOR_TAG: &str = "cs2";

/// How long a walk stays open after a page for the next page to continue it.
const PARK_TTL: Duration = Duration::from_secs(3);
/// Walks kept open at once (the oldest is closed first).
const PARK_MAX: usize = 4;

/// A walk kept open between two pages: the stream (git blocked on its full pipe), the commit
/// read ahead to know there is a next page, and what the next page's cursor must match.
struct Parked {
    walk: u64,
    session: Weak<GenerationClock>,
    query: CommitQuery,
    position: u32,
    stream: ResultStream<CommitSummary>,
    lookahead: CommitSummary,
    /// Closes the walk after [`PARK_TTL`]; dropping it cancels that timer.
    expiry: Option<Release>,
}

type ParkedWalks = Arc<Mutex<Vec<Parked>>>;

/// Searches commits with a [`CommitQuery`] (Specification) and pages the matches, newest first.
///
/// The first page is a walk bounded by the page size (`limit`/`skip` of the query are replaced).
/// A later page continues one walk instead of walking the history again with `--skip` (which
/// re-walks every earlier commit, so paging a long history was quadratic): the walk of the
/// second page is unbounded, and after each page it stays open for [`PARK_TTL`] (at most
/// [`PARK_MAX`] walks; git waits on its full pipe) with the commit read ahead. The cursor names
/// the walk; a page whose walk was closed (expired, evicted, taken by a concurrent page or
/// cancelled) starts a new one at the cursor's offset, so the result never depends on timing.
/// Without a clock nothing stays open and every page walks with `--skip`.
///
/// The cursor records the `refs` and `head` generations of the first page: when refs moved
/// since, the next page would not continue the same walk, so it fails with `Stale` (retryable:
/// start over).
pub struct CommitSearchService {
    clock: Option<Arc<dyn TimerSource>>,
    parked: ParkedWalks,
    next_walk: AtomicU64,
}

impl std::fmt::Debug for CommitSearchService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommitSearchService")
            .field("parked", &lock(&self.parked).len())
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
        Self {
            clock: deps.clock,
            parked: Arc::default(),
            next_walk: AtomicU64::new(1),
        }
    }

    /// Walks kept open for a next page (tests and diagnostics).
    pub fn open_walks(&self) -> usize {
        lock(&self.parked).len()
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
                let Some(cursor) = cursor else {
                    return self.skip_page(session, q, size, 0, gens, &scope).await;
                };
                let parts = decode_cursor(cursor, CURSOR_TAG, 3)?;
                let (Some(cursor_gens), Some(count), Some(walk)) =
                    (parts.first(), parts.get(1), parts.get(2))
                else {
                    return Err(invalid_cursor());
                };
                let skip = parse_count(count)
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(invalid_cursor)?;
                let walk = parse_count(walk).ok_or_else(invalid_cursor)?;
                if *cursor_gens != gens {
                    return Err(app_error(
                        ErrorCode::Stale,
                        "error.search.stale",
                        "The branches changed since the search started; search again.",
                        &[],
                    ));
                }
                let query = walk_query(q);
                let (stream, items) = match self.take(walk, session, &query, skip) {
                    Some(p) => (p.stream, vec![p.lookahead]),
                    None if self.clock.is_none() => {
                        return self.skip_page(session, q, size, skip, gens, &scope).await;
                    }
                    None => {
                        // Its own token: the walk outlives this call while it is parked.
                        let opts = CallOptions {
                            cancel: CancellationToken::new(),
                            timeout: None,
                            ..scope.clone()
                        };
                        let from = CommitQuery {
                            skip: Some(skip),
                            ..query.clone()
                        };
                        (
                            session.engine.log.search(&session.info, &from, &opts),
                            Vec::new(),
                        )
                    }
                };
                let walk = self.next_walk.fetch_add(1, Ordering::Relaxed);
                self.continue_walk(
                    Walk {
                        id: walk,
                        session,
                        query,
                        skip,
                        gens,
                    },
                    stream,
                    items,
                    size,
                    &scope.cancel,
                )
                .await
            },
        )
        .await
    }

    /// A page walked with `--skip` and closed once read (the first page, and every page when
    /// the service has no clock to close parked walks with).
    async fn skip_page(
        &self,
        session: &QuerySession,
        q: &CommitQuery,
        size: u32,
        skip: u32,
        gens: String,
        scope: &CallOptions,
    ) -> Result<Page<CommitSummary>> {
        let query = CommitQuery {
            limit: Some(size.saturating_add(1)),
            skip: Some(skip),
            ..q.clone()
        };
        let stream = session.engine.log.search(&session.info, &query, scope);
        let want = usize::try_from(size)
            .unwrap_or(usize::MAX)
            .saturating_add(1);
        let mut items = collect(stream, want, &scope.cancel).await?;
        if items.len() < want {
            return Ok(Page { items, next: None });
        }
        items.truncate(want - 1);
        // Walk 0 names no walk: the next page opens one.
        let next = encode_cursor(
            CURSOR_TAG,
            &[gens, skip.saturating_add(size).to_string(), "0".to_owned()],
        );
        Ok(Page {
            items,
            next: Some(next),
        })
    }

    /// Reads `size` commits (plus one ahead) of an open walk, then parks it for the next page.
    async fn continue_walk(
        &self,
        w: Walk<'_>,
        mut stream: ResultStream<CommitSummary>,
        mut items: Vec<CommitSummary>,
        size: u32,
        cancel: &CancellationToken,
    ) -> Result<Page<CommitSummary>> {
        let want = usize::try_from(size)
            .unwrap_or(usize::MAX)
            .saturating_add(1);
        while items.len() < want {
            let next = or(async { Some(stream.next().await) }, async {
                cancel.cancelled().await;
                None
            })
            .await;
            match next {
                Some(Some(item)) => items.push(item),
                Some(None) | None => break,
            }
        }
        if let Some(reason) = cancel.reason() {
            // Dropping the stream stops git; the next page starts a new walk.
            return Err(reason);
        }
        if items.len() < want {
            stream.completion().await?;
            return Ok(Page { items, next: None });
        }
        let Some(lookahead) = items.pop() else {
            return Err(AppError::internal("a full page has no commit read ahead"));
        };
        let position = w.skip.saturating_add(size);
        let next = encode_cursor(
            CURSOR_TAG,
            &[w.gens, position.to_string(), w.id.to_string()],
        );
        self.park(Parked {
            walk: w.id,
            session: Arc::downgrade(&w.session.generations),
            query: w.query,
            position,
            stream,
            lookahead,
            expiry: None,
        });
        Ok(Page {
            items,
            next: Some(next),
        })
    }

    /// Keeps `p` open for [`PARK_TTL`] (closing the oldest walk beyond [`PARK_MAX`]).
    fn park(&self, mut p: Parked) {
        let Some(clock) = &self.clock else {
            return;
        };
        let walk = p.walk;
        let parked = Arc::downgrade(&self.parked);
        p.expiry = Some(clock.set_timeout(
            PARK_TTL,
            Box::new(move || {
                if let Some(parked) = parked.upgrade() {
                    let expired = {
                        let mut all = lock(&parked);
                        all.iter()
                            .position(|x| x.walk == walk)
                            .map(|i| all.remove(i))
                    };
                    // Closed outside the lock (dropping the stream stops git).
                    drop(expired);
                }
            }),
        ));
        let evicted = {
            let mut all = lock(&self.parked);
            all.push(p);
            let over = all.len().saturating_sub(PARK_MAX);
            all.drain(..over).collect::<Vec<_>>()
        };
        drop(evicted);
    }

    /// Takes the parked walk `walk` when it continues `query` of `session` at `position`.
    fn take(
        &self,
        walk: u64,
        session: &QuerySession,
        query: &CommitQuery,
        position: u32,
    ) -> Option<Parked> {
        let mut all = lock(&self.parked);
        let i = all.iter().position(|p| p.walk == walk)?;
        let p = all.remove(i);
        drop(all);
        let same = p.position == position
            && p.query == *query
            && p.session
                .upgrade()
                .is_some_and(|g| Arc::ptr_eq(&g, &session.generations));
        // A walk that does not match is closed (its cursor was the only way to continue it).
        same.then_some(p)
    }
}

/// What a page of an open walk needs to park it again.
struct Walk<'a> {
    id: u64,
    session: &'a QuerySession,
    query: CommitQuery,
    skip: u32,
    gens: String,
}

/// The query of an open walk: `q` without `limit` and `skip`.
fn walk_query(q: &CommitQuery) -> CommitQuery {
    CommitQuery {
        limit: None,
        skip: None,
        ..q.clone()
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
