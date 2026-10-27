//! The executor the CLI runs a core on (rust-coding-standards.md §14.8: the embedder owns the
//! executor): a `smol` executor driven by the thread that blocks on the main future plus a few
//! helper threads, and the [`Spawner`] the core receives.

use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::thread::JoinHandle;

use gitaverse_api::Spawner;
use smol::channel::{Receiver, Sender};

/// A `smol` executor with helper threads; dropping it stops the helpers and waits for them.
pub struct Runtime {
    ex: Arc<smol::Executor<'static>>,
    stop: Option<Sender<()>>,
    helpers: Vec<JoinHandle<()>>,
}

impl fmt::Debug for Runtime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Runtime")
            .field("helpers", &self.helpers.len())
            .finish_non_exhaustive()
    }
}

impl Runtime {
    /// An executor with `helpers` threads besides the one that calls [`block_on`](Self::block_on)
    /// (a helper that cannot be started is left out: the blocking thread still drives every
    /// task).
    pub fn new(helpers: usize) -> Self {
        let ex = Arc::new(smol::Executor::new());
        let (stop, stopped): (Sender<()>, Receiver<()>) = smol::channel::bounded(1);
        let handles = (0..helpers)
            .filter_map(|n| {
                let ex = Arc::clone(&ex);
                let stopped = stopped.clone();
                std::thread::Builder::new()
                    .name(format!("gitaverse-core-{n}"))
                    .spawn(move || {
                        // Ends when the sender is dropped (`recv` fails).
                        let _ = smol::block_on(ex.run(stopped.recv()));
                    })
                    .ok()
            })
            .collect();
        Self {
            ex,
            stop: Some(stop),
            helpers: handles,
        }
    }

    /// Helper threads for this machine: one per CPU beyond the first, at most three.
    pub fn default_helpers() -> usize {
        std::thread::available_parallelism()
            .map_or(1, usize::from)
            .saturating_sub(1)
            .clamp(1, 3)
    }

    /// The spawner the core and its clients receive.
    pub fn spawner(&self) -> Spawner {
        let ex = Arc::clone(&self.ex);
        Arc::new(move |fut| ex.spawn(fut).detach())
    }

    /// Runs `fut` to completion on the calling thread, which drives the executor meanwhile.
    pub fn block_on<T>(&self, fut: impl Future<Output = T>) -> T {
        smol::block_on(self.ex.run(fut))
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        drop(self.stop.take());
        for helper in self.helpers.drain(..) {
            // A helper that panicked has nothing left to stop.
            let _ = helper.join();
        }
    }
}
