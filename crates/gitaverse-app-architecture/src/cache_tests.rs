//! The cache of models: least recently used first, by count and by bytes; an oversized model is
//! not kept; another detectors version is never returned; ages answers; clearing everything.

use std::sync::Arc;

use futures_lite::future::block_on;
use gitaverse_arch_detect::DETECTORS_VERSION;
use gitaverse_kernel::CallOptions;
use gitaverse_ports::DocumentStorePort;
use gitaverse_testing::InMemoryDocumentStore;
use serde_json::json;

use super::*;
use crate::model::ElementId;
use crate::records::{Ages, FirstSeen, RevInfo};

fn o() -> CallOptions {
    CallOptions::default()
}

fn cache() -> (ModelCache, Arc<InMemoryDocumentStore>) {
    let store = Arc::new(InMemoryDocumentStore::new());
    (
        ModelCache::new(Arc::clone(&store) as Arc<dyn DocumentStorePort>),
        store,
    )
}

/// The model of commit `oid`, padded with `padding` bytes.
fn entry(oid: &str, padding: usize) -> CachedModel {
    let mut model = ArchModel {
        detectors: DETECTORS_VERSION,
        ..ArchModel::default()
    };
    model.system.description = Some(Arc::from("x".repeat(padding)));
    CachedModel {
        detectors: DETECTORS_VERSION,
        oid: oid.to_owned(),
        time: 1_700_000_000,
        model,
    }
}

fn oid(i: usize) -> String {
    format!("{i:040x}")
}

#[test]
fn a_model_is_found_again_by_repository_and_commit_only() {
    let (c, _) = cache();
    assert!(block_on(c.put("repo", &entry(&oid(1), 10), &o())).unwrap());
    assert_eq!(
        block_on(c.get("repo", &oid(1), &o())).unwrap(),
        Some(entry(&oid(1), 10))
    );
    assert_eq!(block_on(c.get("other", &oid(1), &o())).unwrap(), None);
    assert_eq!(block_on(c.get("repo", &oid(2), &o())).unwrap(), None);
}

#[test]
fn keeps_at_most_sixty_models_evicting_the_least_recently_used() {
    let (c, store) = cache();
    for i in 0..MAX_MODELS {
        assert!(block_on(c.put("repo", &entry(&oid(i), 10), &o())).unwrap());
    }
    // Reading the first makes the second the least recently used.
    assert!(block_on(c.get("repo", &oid(0), &o())).unwrap().is_some());
    block_on(c.put("repo", &entry(&oid(999), 10), &o())).unwrap();
    assert_eq!(block_on(c.count(&o())).unwrap(), MAX_MODELS);
    assert!(block_on(c.get("repo", &oid(0), &o())).unwrap().is_some());
    assert!(block_on(c.get("repo", &oid(1), &o())).unwrap().is_none());
    assert!(
        !store
            .names()
            .contains(&model_document("repo", &oid(1), DETECTORS_VERSION))
    );
    assert!(
        store
            .names()
            .contains(&model_document("repo", &oid(999), DETECTORS_VERSION))
    );
}

#[test]
fn keeps_at_most_twenty_four_mebibytes_and_refuses_a_model_over_two() {
    let (c, store) = cache();
    let big = 1_900_000;
    for i in 0..14 {
        assert!(block_on(c.put("repo", &entry(&oid(i), big), &o())).unwrap());
    }
    let n = block_on(c.count(&o())).unwrap();
    assert_eq!(
        n, 13,
        "thirteen models of 1.9 MB fit in 24 MiB, fourteen do not"
    );
    assert!(block_on(c.get("repo", &oid(0), &o())).unwrap().is_none());
    assert!(block_on(c.get("repo", &oid(13), &o())).unwrap().is_some());
    assert!(u64::try_from(n * big).unwrap() <= MAX_TOTAL_BYTES);
    assert!(!block_on(c.put("repo", &entry(&oid(100), 2_200_000), &o())).unwrap());
    assert!(
        !store
            .names()
            .contains(&model_document("repo", &oid(100), DETECTORS_VERSION))
    );
}

#[test]
fn a_model_of_another_detectors_version_is_never_returned() {
    let (c, store) = cache();
    // Under this version's name, but made by another version.
    let mut other = entry(&oid(1), 10);
    other.detectors = DETECTORS_VERSION + 1;
    other.model.detectors = DETECTORS_VERSION + 1;
    let name = model_document("repo", &oid(1), DETECTORS_VERSION);
    block_on(store.write(&name, &serde_json::to_value(&other).unwrap(), None, &o())).unwrap();
    assert_eq!(block_on(c.get("repo", &oid(1), &o())).unwrap(), None);
    // A record that says this version over a model of another.
    let mut mixed = entry(&oid(2), 10);
    mixed.model.detectors = DETECTORS_VERSION + 1;
    let name = model_document("repo", &oid(2), DETECTORS_VERSION);
    block_on(store.write(&name, &serde_json::to_value(&mixed).unwrap(), None, &o())).unwrap();
    assert_eq!(block_on(c.get("repo", &oid(2), &o())).unwrap(), None);
    // A document that is not a cached model.
    let name = model_document("repo", &oid(3), DETECTORS_VERSION);
    block_on(store.write(&name, &json!({ "nope": true }), None, &o())).unwrap();
    assert_eq!(block_on(c.get("repo", &oid(3), &o())).unwrap(), None);
    // Another version stores under another name.
    assert_ne!(
        model_document("repo", &oid(1), DETECTORS_VERSION),
        model_document("repo", &oid(1), DETECTORS_VERSION + 1)
    );
}

fn ages(head: &str) -> Ages {
    let rev = RevInfo {
        oid: head.to_owned(),
        time: 1,
        summary: "s".into(),
    };
    let mut out = Ages {
        head: head.to_owned(),
        window_days: 90,
        ..Ages::default()
    };
    out.parts.insert(
        ElementId::config_key("PORT"),
        FirstSeen {
            by: rev,
            after: None,
            exact: true,
        },
    );
    out
}

#[test]
fn ages_answers_are_kept_per_head_listed_newest_first_and_bounded() {
    let (c, _) = cache();
    block_on(c.put_ages("repo", &ages(&oid(1)), &o())).unwrap();
    block_on(c.put_ages("repo", &ages(&oid(2)), &o())).unwrap();
    block_on(c.put_ages("other", &ages(&oid(3)), &o())).unwrap();
    assert_eq!(
        block_on(c.ages("repo", &oid(1), &o())).unwrap(),
        Some(ages(&oid(1)))
    );
    assert_eq!(block_on(c.ages("repo", &oid(3), &o())).unwrap(), None);
    assert_eq!(
        block_on(c.ages_heads("repo", &o())).unwrap(),
        [oid(2), oid(1)]
    );
    for i in 10..10 + MAX_AGES {
        block_on(c.put_ages("repo", &ages(&oid(i)), &o())).unwrap();
    }
    assert_eq!(block_on(c.ages("repo", &oid(1), &o())).unwrap(), None);
    assert_eq!(
        block_on(c.ages_heads("repo", &o())).unwrap().len(),
        MAX_AGES
    );
}

#[test]
fn clear_removes_every_document_of_the_cache() {
    let (c, store) = cache();
    block_on(c.put("repo", &entry(&oid(1), 10), &o())).unwrap();
    block_on(c.put_ages("repo", &ages(&oid(1)), &o())).unwrap();
    assert_ne!(store.names(), Vec::<String>::new());
    block_on(c.clear(&o())).unwrap();
    assert_eq!(store.names(), Vec::<String>::new());
    assert_eq!(block_on(c.get("repo", &oid(1), &o())).unwrap(), None);
}
