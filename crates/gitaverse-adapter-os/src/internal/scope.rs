//! Per-call cancellation scope and a cancellable sleep (port of `internal/call-scope.ts`).

use std::time::Duration;

use gitaverse_kernel::{AppError, CallOptions, CancellationToken, LinkedToken, TimeoutToken};
use gitaverse_kernel::{Release, TimerSource};

/// The caller's token linked with an optional deadline (`opts.timeout`, else the default) on
/// the adapter's clock. Dropping the scope releases the deadline timer and the link.
pub(crate) struct CallScope {
    linked: LinkedToken,
    _deadline: Option<TimeoutToken>,
}

impl CallScope {
    /// The scope of one call from its options.
    pub(crate) fn new(
        opts: &CallOptions,
        clock: &dyn TimerSource,
        default_timeout: Option<Duration>,
    ) -> Self {
        let deadline = opts
            .timeout
            .or(default_timeout)
            .map(|timeout| CancellationToken::with_timeout(clock, timeout));
        let linked = match &deadline {
            Some(d) => CancellationToken::linked(&[&opts.cancel, d.token()]),
            None => CancellationToken::linked(&[&opts.cancel]),
        };
        Self {
            linked,
            _deadline: deadline,
        }
    }

    /// The linked token (cancelled by the caller or by the deadline).
    pub(crate) fn token(&self) -> &CancellationToken {
        self.linked.token()
    }

    /// The `Cancelled` / `Timeout` error once the scope has aborted.
    pub(crate) fn aborted(&self) -> Option<AppError> {
        self.token().reason()
    }
}

/// Resolves after `delay` of `clock` time, or early when `cancel` is cancelled. Never fails.
pub(crate) async fn sleep(clock: &dyn TimerSource, delay: Duration, cancel: &CancellationToken) {
    if cancel.is_cancelled() {
        return;
    }
    let (tx, rx) = async_channel::bounded::<()>(1);
    let timer: Release = clock.set_timeout(
        delay,
        Box::new(move || {
            let _ = tx.try_send(());
        }),
    );
    let cancelled = cancel.cancelled();
    futures_lite::future::or(
        async {
            let _ = rx.recv().await;
        },
        async {
            let _ = cancelled.await;
        },
    )
    .await;
    drop(timer);
}

#[cfg(test)]
#[path = "scope_tests.rs"]
mod tests;
