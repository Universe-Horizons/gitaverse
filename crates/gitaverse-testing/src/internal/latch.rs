//! A value set at most once that any number of tasks can await (the TS `deferred` promises
//! of the fakes: `exit`, `killed`, `whenStdinClosed`).

use std::future::Future;
use std::sync::{Arc, Mutex};

use event_listener::Event;

use super::lock;

/// Set-once cell with async waiting.
pub(crate) struct Latch<T> {
    value: Mutex<Option<T>>,
    event: Event,
}

impl<T: Clone + Send + 'static> Latch<T> {
    /// An unset latch.
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            value: Mutex::new(None),
            event: Event::new(),
        })
    }

    /// Sets the value unless it is already set; returns whether this call set it.
    pub(crate) fn set(&self, value: T) -> bool {
        {
            let mut slot = lock(&self.value);
            if slot.is_some() {
                return false;
            }
            *slot = Some(value);
        }
        self.event.notify(usize::MAX);
        true
    }

    /// The value, when set.
    pub(crate) fn get(&self) -> Option<T> {
        lock(&self.value).clone()
    }

    /// Resolves with the value once it is set.
    pub(crate) fn wait(self: &Arc<Self>) -> impl Future<Output = T> + Send + 'static + use<T> {
        let this = Arc::clone(self);
        async move {
            loop {
                if let Some(value) = this.get() {
                    return value;
                }
                let listener = this.event.listen();
                if let Some(value) = this.get() {
                    return value;
                }
                listener.await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiters_see_the_first_value_only() {
        let latch = Latch::new();
        let waiting = latch.wait();
        assert!(latch.set(1));
        assert!(!latch.set(2));
        assert_eq!(smol::block_on(waiting), 1);
        assert_eq!(latch.get(), Some(1));
    }
}
