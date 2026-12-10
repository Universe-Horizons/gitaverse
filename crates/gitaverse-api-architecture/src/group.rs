//! The `architecture` method group over [`ArchitectureService`].

use std::sync::Arc;

use gitaverse_api::MethodGroup;
use gitaverse_application::architecture::ArchitectureService;

/// Every method name, in registration order.
pub const ARCHITECTURE_METHOD_NAMES: [&str; 0] = [];

/// Every event name.
pub const ARCHITECTURE_EVENT_NAMES: [&str; 0] = [];

/// What the group serves.
#[derive(Clone)]
pub struct ArchitectureApiDeps {
    /// The service.
    pub service: Arc<ArchitectureService>,
}

impl std::fmt::Debug for ArchitectureApiDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ArchitectureApiDeps")
    }
}

/// Builds the `architecture` group.
pub fn architecture_methods(deps: ArchitectureApiDeps) -> MethodGroup {
    let _service = deps.service;
    MethodGroup::builder("architecture").build()
}
