//! Revision helpers: resolving HEAD and names to object ids under a snapshot read (port of
//! `queries/internal/revs.ts`).

use gitaverse_domain::{HeadKind, Oid, Revspec};
use gitaverse_kernel::{CallOptions, Result};

use super::call::invalid_argument;
use crate::session_view::QuerySession;

/// A revision naming exactly `oid` (validated: full lower-case hex SHA-1 or SHA-256 ids only).
///
/// # Errors
///
/// `InvalidArgument` (`error.query.objectId`) for anything else.
pub(crate) fn oid_revspec(oid: &str) -> Result<Revspec> {
    let hex = oid.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !hex || (oid.len() != 40 && oid.len() != 64) {
        return Err(invalid_argument(
            "error.query.objectId",
            "Not a full object id: {oid}.",
            &[("oid", oid.into())],
        ));
    }
    Revspec::parse(oid)
}

/// HEAD's commit id under a snapshot read, `None` on an unborn branch.
///
/// # Errors
///
/// Engine errors; `Cancelled`/`Timeout` while waiting for the lock.
pub(crate) async fn resolve_head(session: &QuerySession, o: &CallOptions) -> Result<Option<Oid>> {
    session
        .lock
        .snapshot_read(
            |token| async move {
                let opts = CallOptions {
                    cancel: token,
                    ..o.clone()
                };
                let head = session.engine.discovery.head(&session.info, &opts).await?;
                Ok(if head.kind == HeadKind::Unborn {
                    None
                } else {
                    head.oid
                })
            },
            o,
        )
        .await
}

/// Resolves `rev` to a commit id under a snapshot read.
///
/// # Errors
///
/// `UnknownRevision` when it does not resolve; engine errors; `Cancelled`/`Timeout`.
pub(crate) async fn resolve_rev(
    session: &QuerySession,
    rev: &Revspec,
    o: &CallOptions,
) -> Result<Oid> {
    session
        .lock
        .snapshot_read(
            |token| async move {
                let opts = CallOptions {
                    cancel: token,
                    ..o.clone()
                };
                session
                    .engine
                    .log
                    .rev_parse(&session.info, rev, &opts)
                    .await
            },
            o,
        )
        .await
}
