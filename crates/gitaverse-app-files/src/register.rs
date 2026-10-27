//! Registration of the working-file command handlers (port of `files/register.ts`).

use std::fmt;
use std::sync::Arc;

use gitaverse_app_commands::{AnyCommandHandler, CommandRegistry};
use gitaverse_kernel::{Release, Result};
use gitaverse_ports::FileSystemPort;

use crate::handler::file_write_handler;

/// Dependencies of [`working_file_handlers`] (TS `WorkingFileHandlerDeps`, also the TS
/// `FileWriteDeps` of the handler).
#[derive(Clone)]
pub struct WorkingFileHandlerDeps {
    /// The file system the handler reads and writes worktree files through.
    pub fs: Arc<dyn FileSystemPort>,
    /// Largest file written or overwritten, in bytes (default 16 MiB).
    pub max_file_bytes: Option<u64>,
}

impl WorkingFileHandlerDeps {
    /// Deps over `fs` with the default cap.
    pub fn new(fs: Arc<dyn FileSystemPort>) -> Self {
        Self {
            fs,
            max_file_bytes: None,
        }
    }
}

impl fmt::Debug for WorkingFileHandlerDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkingFileHandlerDeps")
            .field("max_file_bytes", &self.max_file_bytes)
            .finish_non_exhaustive()
    }
}

/// The handlers of this module (`file.write`), ready for a `CommandRegistry` (TS
/// `workingFileHandlers`).
pub fn working_file_handlers(deps: &WorkingFileHandlerDeps) -> Vec<Arc<dyn AnyCommandHandler>> {
    vec![Arc::new(file_write_handler(deps))]
}

/// Registers the handlers; the returned [`Release`] unregisters them (TS
/// `registerWorkingFileHandlers`).
///
/// # Errors
///
/// `Internal` when one of the handlers is already registered on `registry` (a defect; TS
/// throws). Handlers registered before the failing one are unregistered again.
pub fn register_working_file_handlers(
    registry: &CommandRegistry,
    deps: &WorkingFileHandlerDeps,
) -> Result<Release> {
    let mut releases = Vec::new();
    for h in working_file_handlers(deps) {
        // On an error, `releases` is dropped, which unregisters what was registered.
        releases.push(registry.register(h)?);
    }
    let registered = Registered(releases);
    Ok(Release::new(move || {
        let mut registered = registered;
        drop(std::mem::take(&mut registered.0));
    }))
}

/// The registrations behind the combined [`Release`]: releasing it drops them (unregistering
/// the handlers); detaching it drops the closure without running it, and then the
/// registrations are detached too (they stay for good).
struct Registered(Vec<Release>);

impl Drop for Registered {
    fn drop(&mut self) {
        for r in self.0.drain(..) {
            r.detach();
        }
    }
}
