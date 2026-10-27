//! The remote command handlers, ready for a `CommandRegistry` (port of
//! `remote/handlers/index.ts` and `handler.ts`).
//!
//! TS `RemoteHandler<K>` (a `CommandHandler` typed with this module's parameter and result
//! maps) is not ported as such: each handler implements `gitaverse_app_commands::CommandHandler`
//! with its own associated types, and registers under its TS command type.

mod fetch;
mod network_step;
mod pull;
mod push;
mod remote_config;

use std::fmt;
use std::sync::Arc;

use gitaverse_app_commands::{AnyCommandHandler, CommandRegistry};
use gitaverse_kernel::{Release, Result};
use gitaverse_ports::{MergePort, RebasePort, RemotePort};

use crate::network::NetworkRuntime;

pub(crate) use fetch::FetchRecordHandler;
pub(crate) use network_step::{network_step, public_changes};
pub(crate) use pull::PullHandler;
pub(crate) use push::{PushDeleteHandler, PushHandler, PushTagsHandler};
pub use push::{tracking_ref_of, with_lease_suggestion};
pub(crate) use remote_config::{
    RemoteAddHandler, RemoteRemoveHandler, RemoteRenameHandler, RemoteSetUrlHandler,
};

/// Collaborators of the remote handlers (TS `RemoteHandlerDeps`).
#[derive(Clone)]
pub struct RemoteHandlerDeps {
    /// The remote engine.
    pub remote: Arc<dyn RemotePort>,
    /// Gate, askpass, proxy and watchdog of network commands.
    pub network: Arc<NetworkRuntime>,
    /// `git merge` for pulls that merge (none: such pulls answer `Unsupported`).
    pub merge: Option<Arc<dyn MergePort>>,
    /// `git rebase` for pulls that rebase (none: such pulls answer `Unsupported`).
    pub rebase: Option<Arc<dyn RebasePort>>,
}

impl fmt::Debug for RemoteHandlerDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteHandlerDeps")
            .field("network", &self.network)
            .field("merge", &self.merge.is_some())
            .field("rebase", &self.rebase.is_some())
            .finish_non_exhaustive()
    }
}

/// Every remote handler (`remote.add`, `remote.remove`, `remote.rename`, `remote.setUrl`,
/// `fetch`, `pull`, `push`, `push.tags`, `push.delete`), bound to `deps`.
pub fn remote_handlers(deps: &RemoteHandlerDeps) -> Vec<Arc<dyn AnyCommandHandler>> {
    vec![
        Arc::new(RemoteAddHandler::new(deps.clone())),
        Arc::new(RemoteRemoveHandler::new(deps.clone())),
        Arc::new(RemoteRenameHandler::new(deps.clone())),
        Arc::new(RemoteSetUrlHandler::new(deps.clone())),
        Arc::new(FetchRecordHandler),
        Arc::new(PullHandler::new(deps.clone())),
        Arc::new(PushHandler::new(deps.clone())),
        Arc::new(PushTagsHandler::new(deps.clone())),
        Arc::new(PushDeleteHandler::new(deps.clone())),
    ]
}

/// Registers [`remote_handlers`]; dropping (or releasing) the returned handle unregisters them.
///
/// # Errors
///
/// The registry's error when a command type is already registered (the handlers registered
/// before it are unregistered again).
pub fn register_remote_handlers(
    registry: &CommandRegistry,
    deps: &RemoteHandlerDeps,
) -> Result<Release> {
    let mut releases = Vec::new();
    for h in remote_handlers(deps) {
        releases.push(registry.register(h)?);
    }
    Ok(Release::new(move || drop(releases)))
}
