//! `CommandRegistry`: the handlers the executor can run (Registry pattern; port of
//! `commands/registry.ts`).

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use gitaverse_kernel::{Release, Result, invariant};

use crate::handler::AnyCommandHandler;
use crate::types::CommandDescriptor;

type Handlers = HashMap<String, Arc<dyn AnyCommandHandler>>;

/// Maps command types to handlers. One handler per type; registering a second one for the same
/// type is a defect (`Err(Internal)`). [`list`](Self::list) is sorted by type for stable
/// palettes.
#[derive(Default)]
pub struct CommandRegistry {
    handlers: Arc<Mutex<Handlers>>,
}

impl fmt::Debug for CommandRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut types: Vec<String> = self.handlers().keys().cloned().collect();
        types.sort();
        f.debug_struct("CommandRegistry")
            .field("types", &types)
            .finish()
    }
}

impl CommandRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    fn handlers(&self) -> MutexGuard<'_, Handlers> {
        self.handlers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers `handler`; the returned [`Release`] unregisters it (a no-op when another
    /// handler has replaced it since). Keep it, or [`Release::detach`] it to register for good.
    ///
    /// # Errors
    ///
    /// `Internal` when a handler for the same type is already registered (a defect).
    pub fn register(&self, handler: Arc<dyn AnyCommandHandler>) -> Result<Release> {
        let command_type = handler.command_type().to_owned();
        let stored = Arc::downgrade(&handler);
        {
            let mut handlers = self.handlers();
            invariant(
                !handlers.contains_key(&command_type),
                &format!("a handler for {command_type} is already registered"),
            )?;
            handlers.insert(command_type.clone(), handler);
        }
        let map: Weak<Mutex<Handlers>> = Arc::downgrade(&self.handlers);
        Ok(Release::new(move || {
            let Some(map) = map.upgrade() else { return };
            let mut handlers = map.lock().unwrap_or_else(PoisonError::into_inner);
            let same = handlers
                .get(&command_type)
                .is_some_and(|h| stored.upgrade().is_some_and(|s| Arc::ptr_eq(h, &s)));
            if same {
                handlers.remove(&command_type);
            }
        }))
    }

    /// The handler of `command_type`.
    pub fn get(&self, command_type: &str) -> Option<Arc<dyn AnyCommandHandler>> {
        self.handlers().get(command_type).cloned()
    }

    /// Descriptors of every registered handler, sorted by type.
    pub fn list(&self) -> Vec<CommandDescriptor> {
        let mut out: Vec<CommandDescriptor> =
            self.handlers().values().map(|h| h.descriptor()).collect();
        out.sort_by(|a, b| a.command_type.cmp(&b.command_type));
        out
    }
}
