//! Reading bounded prefixes of `ResultStream`s (port of `queries/internal/stream.ts`).

use futures_lite::StreamExt;
use futures_lite::future::or;
use gitaverse_kernel::{CancellationToken, Result, ResultStream};

/// Collects at most `max` records of `stream`, then cancels it (the cancellation is not an
/// error). Iteration stops early when `cancel` is cancelled.
///
/// # Errors
///
/// The stream's error when it failed before `max` records arrived; `Cancelled`/`Timeout` from
/// `cancel`.
pub(crate) async fn collect<T: Send + 'static>(
    mut stream: ResultStream<T>,
    max: usize,
    cancel: &CancellationToken,
) -> Result<Vec<T>> {
    let mut items = Vec::new();
    if max == 0 {
        stream.cancel();
        return Ok(items);
    }
    loop {
        let next = or(async { Some(stream.next().await) }, async {
            cancel.cancelled().await;
            None
        })
        .await;
        match next {
            Some(Some(item)) => {
                items.push(item);
                if items.len() >= max {
                    break;
                }
            }
            Some(None) | None => break,
        }
    }
    if let Some(reason) = cancel.reason() {
        stream.cancel();
        return Err(reason);
    }
    if items.len() >= max {
        stream.cancel();
        return Ok(items);
    }
    stream.completion().await?;
    Ok(items)
}
