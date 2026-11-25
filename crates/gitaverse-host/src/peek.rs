//! A read-only look at one saved app-state document before the core starts (Rust addition,
//! F-020): the desktop reads the window's bounds and layout this way, because a window cannot
//! be moved once it is open.

use std::sync::Arc;

use gitaverse_adapter_os::{JsonFileDocumentStore, OsEnv, OsFileSystem};
use gitaverse_application::{AppStateDocument, AppStateKey, migrate_document};
use gitaverse_kernel::{CallOptions, Result};
use gitaverse_ports::{DocumentStorePort, EnvPort, FileSystemPort};

use crate::config::{APP_NAME, ConfigInput, resolve_core_config};
use crate::core::CoreOptions;

/// Reads the saved document of `key` from the app state [`create_core`](crate::create_core)
/// would use with `options` (the same environment, data directory and store override), upgrading
/// it in memory through the migrations and validating it.
///
/// It never writes: no upgraded copy, no backup, no quarantine (the core does those when it
/// loads). It is safe beside a starting core, whose writes are atomic renames.
///
/// # Errors
///
/// The environment's or the configuration's errors, the store's read errors, and the
/// document's: `ParseError` when it is invalid, `Unsupported` when a newer build wrote it.
/// `Ok(None)` when nothing is saved.
pub async fn peek_app_state(
    options: &CoreOptions,
    key: AppStateKey,
) -> Result<Option<AppStateDocument>> {
    let env: Arc<dyn EnvPort> = match options.env.clone() {
        Some(env) => env,
        None => Arc::new(OsEnv::new(APP_NAME)?),
    };
    let config = resolve_core_config(
        &ConfigInput {
            app_data_dir: options.app_data_dir.clone(),
            log_level: options.log_level,
            limits: options.limits,
        },
        &*env,
    )?;
    let store: Arc<dyn DocumentStorePort> = if let Some(store) = options.overrides.store.clone() {
        store
    } else {
        let fs: Arc<dyn FileSystemPort> = options
            .overrides
            .fs
            .clone()
            .unwrap_or_else(|| Arc::new(OsFileSystem::new()));
        Arc::new(JsonFileDocumentStore::new(config.state_dir, fs, None))
    };
    let Some(stored) = store
        .read(key.document_name(), &CallOptions::default())
        .await?
    else {
        return Ok(None);
    };
    let migrated = migrate_document(key, stored.doc)?;
    AppStateDocument::parse(key, &migrated.doc).map(Some)
}
