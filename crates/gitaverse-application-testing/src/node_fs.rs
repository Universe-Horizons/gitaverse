//! The real file system for sessions on real temporary repositories (port of `node-fs.ts`).
//!
//! TypeScript kept a small `FileSystemPort` over `node:fs/promises` here because
//! `adapter-node` was not an allowed dependency; the Rust crate may use `gitaverse-adapter-os`,
//! so this is the production `OsFileSystem`. Errors are `NotFound` or `Io` results (never
//! panics), with the path and the OS error name (`errno` detail; TS `osCode`).

use std::sync::{Arc, OnceLock};

use gitaverse_adapter_os::OsFileSystem;
use gitaverse_ports::FileSystemPort;

/// The real file system (TS `nodeFileSystem`): one shared `OsFileSystem`.
pub fn node_file_system() -> Arc<dyn FileSystemPort> {
    static FS: OnceLock<Arc<OsFileSystem>> = OnceLock::new();
    let fs = FS.get_or_init(|| Arc::new(OsFileSystem::new()));
    Arc::clone(fs) as Arc<dyn FileSystemPort>
}
