//! Port of `appstate/index.test.ts` (the module barrel: the crate root).

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::json;

use crate::{
    APP_STATE_KEYS, AppStateDocs, AppStateKey, AppStateService, MIGRATIONS, migrate_document,
};

#[test]
fn exposes_the_public_surface_of_the_plan_service_schemas_migrations() {
    let store = Arc::new(gitaverse_testing::InMemoryDocumentStore::new());
    let clock = Arc::new(gitaverse_testing::FakeClock::new());
    let service = AppStateService::new(store, clock);
    assert!(service.recents().list().is_empty());
    // Every key has a document (TS `appStateSchemas`) and a document name.
    let docs = AppStateDocs::empty();
    let keys: BTreeSet<AppStateKey> = APP_STATE_KEYS
        .into_iter()
        .map(|k| docs.get(k).key())
        .collect();
    assert_eq!(keys.len(), APP_STATE_KEYS.len());
    let names: BTreeSet<&str> = APP_STATE_KEYS.iter().map(|k| k.document_name()).collect();
    assert_eq!(names.len(), APP_STATE_KEYS.len());
    assert!(!MIGRATIONS.is_empty());
    assert!(migrate_document(AppStateKey::Recents, json!([])).is_ok());
}
