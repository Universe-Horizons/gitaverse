//! The "rewrites published commits" warning of amend and reset (F-044). Port of
//! `local/internal/published.ts`.

use gitaverse_app_commands::{CommandContext, Warning};
use gitaverse_app_queries::PublishedStateService;
use gitaverse_domain::Oid;
use gitaverse_kernel::{ErrorCode, Result};

use crate::support::warning_with;

/// A warning when one of `oids` is reachable from a remote-tracking branch. A failing check is
/// not fatal (the command may still run): it is logged and yields no warning; cancellation and
/// timeouts are returned.
pub(crate) async fn published_warnings(
    ctx: &CommandContext,
    published: &PublishedStateService,
    oids: &[Oid],
    code: &str,
    fallback: &str,
) -> Result<Vec<Warning>> {
    if oids.is_empty() {
        return Ok(Vec::new());
    }
    let answers = match published
        .is_published(&ctx.session, oids, &ctx.call_options())
        .await
    {
        Ok(a) => a,
        Err(e) if matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout) => return Err(e),
        Err(e) => {
            tracing::debug!(code = e.code().as_str(), "published check failed");
            return Ok(Vec::new());
        }
    };
    let hits: Vec<&str> = oids
        .iter()
        .filter(|oid| answers.iter().any(|(o, p)| *p && o == *oid))
        .map(Oid::as_str)
        .collect();
    if hits.is_empty() {
        return Ok(Vec::new());
    }
    Ok(vec![warning_with(
        code,
        fallback,
        "commits",
        hits.join(","),
    )])
}
