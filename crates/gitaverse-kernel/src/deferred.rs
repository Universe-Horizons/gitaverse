//! A one-shot value with a separate settle handle (port of `packages/kernel/src/deferred.ts`,
//! the Node 18 replacement for `Promise.withResolvers`). Mostly used by fakes and tests to
//! control when an operation completes.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use crate::wake::lock;

struct State<T> {
    value: Option<T>,
    settled: bool,
    resolvers: usize,
    waker: Option<Waker>,
}

/// The settle side of [`deferred`]. Clones settle the same value.
pub struct Resolver<T> {
    shared: Arc<Mutex<State<T>>>,
}

/// The waiting side of [`deferred`]: resolves with `Some(value)` once settled, or `None` when
/// every [`Resolver`] was dropped without settling.
pub struct Deferred<T> {
    shared: Arc<Mutex<State<T>>>,
}

/// Creates a [`Resolver`] and the [`Deferred`] it settles. Settling more than once is a no-op,
/// as with a promise.
pub fn deferred<T>() -> (Resolver<T>, Deferred<T>) {
    let shared = Arc::new(Mutex::new(State {
        value: None,
        settled: false,
        resolvers: 1,
        waker: None,
    }));
    (
        Resolver {
            shared: Arc::clone(&shared),
        },
        Deferred { shared },
    )
}

impl<T> Resolver<T> {
    /// Settles with `value`; returns `false` (dropping `value`) when already settled.
    pub fn resolve(&self, value: T) -> bool {
        let waker = {
            let mut state = lock(&self.shared);
            if state.settled {
                return false;
            }
            state.settled = true;
            state.value = Some(value);
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
        true
    }

    /// Whether the value has been settled.
    pub fn is_settled(&self) -> bool {
        lock(&self.shared).settled
    }
}

impl<T> Clone for Resolver<T> {
    fn clone(&self) -> Self {
        lock(&self.shared).resolvers += 1;
        Self {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl<T> Drop for Resolver<T> {
    fn drop(&mut self) {
        let waker = {
            let mut state = lock(&self.shared);
            state.resolvers -= 1;
            if state.resolvers == 0 && !state.settled {
                state.waker.take()
            } else {
                None
            }
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl<T> Future for Deferred<T> {
    type Output = Option<T>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let mut state = lock(&self.shared);
        if let Some(value) = state.value.take() {
            return Poll::Ready(Some(value));
        }
        if state.settled || state.resolvers == 0 {
            return Poll::Ready(None);
        }
        state.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl<T> fmt::Debug for Resolver<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Resolver")
            .field("settled", &self.is_settled())
            .finish()
    }
}

impl<T> fmt::Debug for Deferred<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Deferred")
            .field("settled", &lock(&self.shared).settled)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{AppError, ErrorCode};
    use crate::result::Result;

    #[test]
    fn resolves() {
        let (resolver, d) = deferred::<i32>();
        assert!(resolver.resolve(1));
        assert!(!resolver.resolve(2));
        assert_eq!(smol::block_on(d), Some(1));
    }

    #[test]
    fn rejects() {
        let (resolver, d) = deferred::<Result<i32>>();
        resolver.resolve(Err(AppError::internal("no")));
        let e = smol::block_on(d).unwrap().unwrap_err();
        assert_eq!(e.code(), ErrorCode::Internal);
        assert_eq!(e.cause().unwrap().message, "no");
    }

    #[test]
    fn resolves_none_when_every_resolver_is_dropped() {
        let (resolver, d) = deferred::<i32>();
        let other = resolver.clone();
        drop(resolver);
        drop(other);
        assert_eq!(smol::block_on(d), None);
    }
}
