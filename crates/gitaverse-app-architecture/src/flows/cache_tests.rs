//! The flows cache: lookups, the newest result of a repository, the limits, versions and
//! clearing.

use futures_lite::future::block_on;
use gitaverse_app_analysis::AnalysisBackend;
use gitaverse_ports::ModelUsage;
use gitaverse_testing::InMemoryDocumentStore;

use super::*;
use crate::flows::FlowsDropped;
use crate::flows::tests::o;

fn result(key: &str, note: &str) -> FlowsResult {
    FlowsResult {
        flows: Vec::new(),
        descriptions: Vec::new(),
        dropped: FlowsDropped::default(),
        notes: vec![note.to_owned()],
        usage: ModelUsage::default(),
        cost_usd: Some(0.1),
        cost_reported: false,
        served_model: "claude-opus-5-5".to_owned(),
        backend: AnalysisBackend::ClaudeCode,
        result_key: key.to_owned(),
    }
}

fn stored(key: &str, repo: &str, at: i64) -> Stored {
    Stored {
        version: FLOWS_PROMPT_VERSION,
        repo: repo.to_owned(),
        made_at_ms: at,
        result: result(key, ""),
    }
}

fn cache() -> (Arc<InMemoryDocumentStore>, FlowsCache) {
    let store = Arc::new(InMemoryDocumentStore::new());
    let cache = FlowsCache::new(Arc::clone(&store) as Arc<dyn DocumentStorePort>);
    (store, cache)
}

#[test]
fn a_stored_result_is_found_by_its_key_and_the_newest_by_its_repository() {
    let (store, c) = cache();
    assert_eq!(block_on(c.get("k1", &o())).unwrap(), None);
    assert_eq!(block_on(c.newest("repo", &o())).unwrap(), None);
    assert!(block_on(c.put(&stored("k1", "repo", 10), &o())).unwrap());
    assert!(block_on(c.put(&stored("k2", "repo", 30), &o())).unwrap());
    assert!(block_on(c.put(&stored("k3", "other", 50), &o())).unwrap());
    assert!(block_on(c.put(&stored("k4", "repo", 20), &o())).unwrap());
    assert!(block_on(c.contains("k1", &o())).unwrap());
    assert_eq!(
        block_on(c.get("k1", &o())).unwrap().map(|s| s.made_at_ms),
        Some(10)
    );
    // The newest made, not the last stored or the last read.
    let newest = block_on(c.newest("repo", &o())).unwrap().unwrap();
    assert_eq!(newest.result.result_key, "k2");
    assert_eq!(
        block_on(c.newest("other", &o()))
            .unwrap()
            .map(|s| s.result.result_key),
        Some("k3".to_owned())
    );
    assert!(
        store
            .names()
            .iter()
            .all(|n| n.starts_with("architecture/flows/"))
    );
}

#[test]
fn at_most_twenty_results_are_kept_least_recently_used_first_out() {
    let (_, c) = cache();
    for i in 0..MAX_RESULTS {
        let at = i64::try_from(i).unwrap();
        block_on(c.put(&stored(&format!("k{i}"), "repo", at), &o())).unwrap();
    }
    // Reading k0 makes k1 the least recently used.
    assert!(block_on(c.get("k0", &o())).unwrap().is_some());
    block_on(c.put(&stored("new", "repo", 99), &o())).unwrap();
    assert_eq!(block_on(c.count(&o())).unwrap(), MAX_RESULTS);
    assert!(block_on(c.contains("k0", &o())).unwrap());
    assert!(!block_on(c.contains("k1", &o())).unwrap());
    assert!(block_on(c.contains("new", &o())).unwrap());
}

#[test]
fn the_bytes_are_bounded_and_a_result_too_large_is_not_kept() {
    let (_, c) = cache();
    let big = |key: &str| Stored {
        result: result(key, &"n".repeat(1024 * 1024)),
        ..stored(key, "repo", 1)
    };
    for k in ["a", "b", "c", "d"] {
        assert!(block_on(c.put(&big(k), &o())).unwrap());
    }
    // Four results of a little over 1 MiB do not fit in 4 MiB: the oldest went.
    assert!(!block_on(c.contains("a", &o())).unwrap());
    assert!(block_on(c.contains("d", &o())).unwrap());
    let huge = Stored {
        result: result("h", &"n".repeat(5 * 1024 * 1024)),
        ..stored("h", "repo", 1)
    };
    assert!(!block_on(c.put(&huge, &o())).unwrap());
    assert!(!block_on(c.contains("h", &o())).unwrap());
}

#[test]
fn a_result_of_another_prompt_version_or_key_is_never_returned() {
    let (store, c) = cache();
    let mut old = stored("k", "repo", 1);
    old.version = FLOWS_PROMPT_VERSION + 1;
    block_on(c.put(&old, &o())).unwrap();
    assert_eq!(block_on(c.get("k", &o())).unwrap(), None);
    assert_eq!(block_on(c.newest("repo", &o())).unwrap(), None);
    // A document under one key holding another key's result is not that key's.
    let other = serde_json::to_value(stored("other", "repo", 1)).unwrap();
    block_on(store.write("architecture/flows/r/k", &other, None, &o())).ok();
    let current = block_on(store.read("architecture/flows/r/k", &o()))
        .unwrap()
        .map(|d| d.version);
    block_on(store.write("architecture/flows/r/k", &other, current, &o())).unwrap();
    assert_eq!(block_on(c.get("k", &o())).unwrap(), None);
}

#[test]
fn clear_removes_every_result_and_the_index() {
    let (store, c) = cache();
    block_on(c.put(&stored("k1", "repo", 1), &o())).unwrap();
    block_on(c.put(&stored("k2", "repo", 2), &o())).unwrap();
    block_on(c.clear(&o())).unwrap();
    assert_eq!(block_on(c.count(&o())).unwrap(), 0);
    assert!(store.names().is_empty(), "{:?}", store.names());
    block_on(c.clear(&o())).unwrap();
}
