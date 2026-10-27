//! Types shared by several query services (port of `queries/types.ts`).

use std::sync::Arc;

use gitaverse_kernel::TimerSource;
use serde::Serialize;

/// One page of a paged list. `next` is an opaque cursor for the following page, absent on the
/// last page. Cursors are plain strings so they cross the API boundary unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page<T> {
    /// The items of this page.
    pub items: Vec<T>,
    /// The cursor of the next page; `None` on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// Default and maximum page size of a paged service (TS `{ default, max } as const`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageSize {
    /// Page size when the caller gives none.
    pub default: u32,
    /// Largest accepted page size.
    pub max: u32,
}

/// Optional collaborators of the services whose constructors the plan does not fix.
///
/// - `clock`: turns `CallOptions::timeout` into one deadline for a whole call (without it the
///   timeout is handed to every child call individually).
///
/// The TS `logger` is the `tracing` facade (rust-coding-standards.md §8).
#[derive(Clone, Default)]
pub struct QueryServiceDeps {
    /// Deadline clock of whole calls.
    pub clock: Option<Arc<dyn TimerSource>>,
}

impl std::fmt::Debug for QueryServiceDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QueryServiceDeps")
            .field("clock", &self.clock.is_some())
            .finish()
    }
}
