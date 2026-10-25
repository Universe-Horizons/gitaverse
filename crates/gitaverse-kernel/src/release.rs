//! [`Release`]: the RAII port of the TypeScript `Release` handle.

use std::fmt;
use std::sync::Mutex;

type Action = Box<dyn FnOnce() + Send>;

/// A release handle: runs its action exactly once, when dropped or on [`Release::release`].
///
/// Used for listener registrations, timers, attachments and subscriptions. Dropping it releases,
/// so keep it alive as long as the registration must last, or call [`Release::detach`] to keep
/// the registration for good.
#[must_use = "dropping a Release releases the registration immediately"]
pub struct Release {
    action: Mutex<Option<Action>>,
}

impl Release {
    /// A handle that runs `action` when released.
    pub fn new(action: impl FnOnce() + Send + 'static) -> Self {
        Self {
            action: Mutex::new(Some(Box::new(action))),
        }
    }

    /// A handle with nothing to release.
    pub fn noop() -> Self {
        Self {
            action: Mutex::new(None),
        }
    }

    /// Releases now (the same as dropping the handle).
    pub fn release(self) {
        drop(self);
    }

    /// Forgets the handle without releasing: the registration stays for the lifetime of
    /// whatever it is registered with.
    pub fn detach(self) {
        let mut this = self;
        this.take();
    }

    /// Whether the handle still has something to release.
    pub fn is_armed(&self) -> bool {
        crate::wake::lock(&self.action).is_some()
    }

    fn take(&mut self) -> Option<Action> {
        self.action
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

impl Drop for Release {
    fn drop(&mut self) {
        if let Some(action) = self.take() {
            action();
        }
    }
}

impl fmt::Debug for Release {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Release")
            .field("armed", &self.is_armed())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn runs_once_on_drop_or_release_and_never_after_detach() {
        let n = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&n);
        let r = Release::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        });
        assert!(r.is_armed());
        r.release();
        assert_eq!(n.load(Ordering::SeqCst), 1);
        let c = Arc::clone(&n);
        drop(Release::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        }));
        assert_eq!(n.load(Ordering::SeqCst), 2);
        let c = Arc::clone(&n);
        Release::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        })
        .detach();
        assert_eq!(n.load(Ordering::SeqCst), 2);
        assert!(!Release::noop().is_armed());
    }
}
