//! `ProcessSpawnerPort` (port of `src/process`).

mod pipe;
pub(crate) mod resolve;
mod spawner;

pub use spawner::{OsProcessSpawner, OsProcessSpawnerOptions};

#[cfg(test)]
#[path = "resolve_tests.rs"]
mod resolve_tests;
