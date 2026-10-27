//! `FileHistoryService`: the commits that touched one file, following renames (F-033). Port of
//! `queries/file-history-service.ts`.

use std::sync::Arc;

use gitaverse_domain::{FileHistoryEntry, RepoRelativePath};
use gitaverse_kernel::{CallOptions, Priority, Result, TimerSource};
use gitaverse_ports::FileHistoryOptions;

use crate::internal::call::scoped;
use crate::internal::cursor::{
    decode_cursor, encode_cursor, invalid_cursor, page_size, parse_count,
};
use crate::internal::revs::{oid_revspec, resolve_head};
use crate::internal::stream::collect;
use crate::session_view::QuerySession;
use crate::types::{Page, PageSize, QueryServiceDeps};

/// Default and maximum page sizes of [`FileHistoryService::page`] (TS `fileHistoryPageSize`).
pub const FILE_HISTORY_PAGE_SIZE: PageSize = PageSize {
    default: 100,
    max: 1000,
};

const CURSOR_TAG: &str = "fh1";

/// Pages through the history of a file (`git log --follow`), newest first.
///
/// The first page pins HEAD's commit id in the cursor, so later pages continue the same walk
/// even when HEAD moves in between (a snapshot read: the lock is held only while HEAD is
/// resolved).
pub struct FileHistoryService {
    clock: Option<Arc<dyn TimerSource>>,
}

impl std::fmt::Debug for FileHistoryService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileHistoryService").finish_non_exhaustive()
    }
}

impl Default for FileHistoryService {
    fn default() -> Self {
        Self::new(QueryServiceDeps::default())
    }
}

impl FileHistoryService {
    /// A service with `deps`.
    pub fn new(deps: QueryServiceDeps) -> Self {
        Self { clock: deps.clock }
    }

    /// One page of `path`'s history, following renames. An unborn HEAD has no history (an
    /// empty last page).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a bad cursor or a page size outside `1..=1000`; engine errors;
    /// `Cancelled`/`Timeout`.
    pub async fn page(
        &self,
        session: &QuerySession,
        path: &RepoRelativePath,
        cursor: Option<&str>,
        limit: Option<u32>,
        o: &CallOptions,
    ) -> Result<Page<FileHistoryEntry>> {
        scoped(
            o,
            self.clock.as_ref(),
            Priority::Interactive,
            |scope| async move {
                let size = page_size(
                    limit,
                    FILE_HISTORY_PAGE_SIZE.default,
                    FILE_HISTORY_PAGE_SIZE.max,
                )?;
                let (start, skip) = match cursor {
                    None => match resolve_head(session, &scope).await? {
                        None => {
                            return Ok(Page {
                                items: Vec::new(),
                                next: None,
                            });
                        }
                        Some(head) => (head.as_str().to_owned(), 0),
                    },
                    Some(cursor) => {
                        let parts = decode_cursor(cursor, CURSOR_TAG, 2)?;
                        let (Some(oid), Some(count)) = (parts.first(), parts.get(1)) else {
                            return Err(invalid_cursor());
                        };
                        let n = parse_count(count).ok_or_else(invalid_cursor)?;
                        let n = u32::try_from(n).map_err(|_| invalid_cursor())?;
                        (oid.clone(), n)
                    }
                };
                let since = oid_revspec(&start)?;
                let stream = session.engine.history.history(
                    &session.info,
                    path,
                    &FileHistoryOptions {
                        follow: true,
                        limit: Some(size.saturating_add(1)),
                        skip: Some(skip),
                        since: Some(since),
                    },
                    &scope,
                );
                let want = usize::try_from(size)
                    .unwrap_or(usize::MAX)
                    .saturating_add(1);
                let mut items = collect(stream, want, &scope.cancel).await?;
                if items.len() < want {
                    return Ok(Page { items, next: None });
                }
                items.truncate(want - 1);
                let next =
                    encode_cursor(CURSOR_TAG, &[start, skip.saturating_add(size).to_string()]);
                Ok(Page {
                    items,
                    next: Some(next),
                })
            },
        )
        .await
    }
}
