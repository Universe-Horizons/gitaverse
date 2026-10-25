//! OS ports: processes, file system, file watching, time, environment, documents, HTTP and
//! GPG.

pub(crate) mod clock;
pub(crate) mod document_store;
pub(crate) mod env;
pub(crate) mod file_system;
pub(crate) mod file_watcher;
pub(crate) mod gpg;
pub(crate) mod http;
pub(crate) mod process;
