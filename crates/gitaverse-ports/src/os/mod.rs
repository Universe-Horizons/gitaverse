//! OS ports: processes, file system, file watching, time, environment, documents, HTTP and
//! GPG, plus the credential store, pty, external launcher, loopback listener and secure random
//! ports consolidated in wave 2, and the language-model and secret-store ports of "Analyse with
//! Claude" (Rust additions).

pub(crate) mod clock;
pub(crate) mod credentials;
pub(crate) mod document_store;
pub(crate) mod env;
pub(crate) mod file_system;
pub(crate) mod file_watcher;
pub(crate) mod gpg;
pub(crate) mod http;
pub(crate) mod language_model;
pub(crate) mod launcher;
pub(crate) mod loopback;
pub(crate) mod process;
pub(crate) mod pty;
pub(crate) mod random;
pub(crate) mod secret_store;
