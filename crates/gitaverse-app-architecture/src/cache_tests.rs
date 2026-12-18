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
fn keeps_at_most_sixty_four_mebibytes_and_refuses_a_model_over_eight() {
    let (c, store) = cache();
    let big = 7_900_000;
    for i in 0..9 {
        assert!(block_on(c.put("repo", &entry(&oid(i), big), &o())).unwrap());
    }
    let n = block_on(c.count(&o())).unwrap();
    assert_eq!(n, 8, "eight models of 7.9 MB fit in 64 MiB, nine do not");
    assert!(block_on(c.get("repo", &oid(0), &o())).unwrap().is_none());
    assert!(block_on(c.get("repo", &oid(8), &o())).unwrap().is_some());
    assert!(u64::try_from(n * big).unwrap() <= MAX_TOTAL_BYTES);
    // A model of 3.8 MiB, as a large repository's, is kept.
    assert!(block_on(c.put("repo", &entry(&oid(50), 4_000_000), &o())).unwrap());
    assert!(!block_on(c.put("repo", &entry(&oid(100), 8_400_000), &o())).unwrap());
    assert!(
        !store
            .names()
            .contains(&model_document("repo", &oid(100), DETECTORS_VERSION))
    );
}

#[test]
fn a_hit_on_the_most_recently_used_model_writes_nothing() {
    let (c, store) = cache();
    block_on(c.put("repo", &entry(&oid(1), 10), &o())).unwrap();
    block_on(c.put("repo", &entry(&oid(2), 10), &o())).unwrap();
    let before = store.writes().len();
    assert!(block_on(c.get("repo", &oid(2), &o())).unwrap().is_some());
    assert_eq!(store.writes().len(), before, "already the newest");
    assert!(block_on(c.get("repo", &oid(1), &o())).unwrap().is_some());
    assert_eq!(
        writes(&store)[before..],
        ["architecture/index".to_owned()],
        "one write moves it"
    );
    let before = store.writes().len();
    assert!(block_on(c.get("repo", &oid(1), &o())).unwrap().is_some());
    assert_eq!(store.writes().len(), before);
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

// ------------------------------------------------------------------ the last model of a folder

use std::path::PathBuf;

use gitaverse_arch_detect::Budget;
use gitaverse_testing::DocumentStoreOp;

use crate::paths::Root;
use crate::walk::Limits;

fn root(real: &str) -> Root {
    Root {
        path: PathBuf::from(real),
        real: PathBuf::from(real),
    }
}

/// The key of the full read of the folder `real`.
fn key(real: &str) -> String {
    folder_key(&root(real), Limits::default(), &Budget::default(), false)
}

/// A model padded with `padding` bytes.
fn model(padding: usize) -> ArchModel {
    entry("0", padding).model
}

/// Stores a model over the entry's document as a lookup finds it, as a discovery does.
fn put(c: &ModelCache, key: &str, fingerprint: &str, padding: usize) -> bool {
    let version = block_on(c.folder(key, fingerprint, &o())).unwrap().version;
    block_on(c.put_folder(key, fingerprint, 7, &model(padding), version, &o())).unwrap()
}

fn get(c: &ModelCache, key: &str, fingerprint: &str) -> Option<(u32, ArchModel)> {
    block_on(c.folder(key, fingerprint, &o())).unwrap().hit
}

fn writes(store: &InMemoryDocumentStore) -> Vec<String> {
    store.writes().into_iter().map(|w| w.name).collect()
}

#[test]
fn a_folder_key_names_the_folder_the_shape_of_the_read_and_the_detectors() {
    let full = key("/work/shop");
    assert_eq!(
        full.len(),
        16 + 1 + 8 + 1 + DETECTORS_VERSION.to_string().len()
    );
    assert!(full.ends_with(&format!("-{DETECTORS_VERSION}")));
    assert_eq!(full, key("/work/shop"));
    assert_ne!(full, key("/work/shop-2"));
    let shop = root("/work/shop");
    let others = [
        folder_key(&shop, Limits::default(), &Budget::default(), true),
        folder_key(&shop, Limits::default(), &Budget::quick(), false),
        folder_key(
            &shop,
            Limits {
                max_dirs: 2_000,
                max_files: 2_000,
            },
            &Budget::default(),
            false,
        ),
    ];
    for other in &others {
        assert_ne!(other, &full);
        assert_eq!(other.get(..16), full.get(..16), "the same folder");
    }
}

#[test]
fn a_folder_entry_is_found_again_by_its_key_and_fingerprint_only() {
    let (c, _) = cache();
    let shop = key("/work/shop");
    assert!(put(&c, &shop, "fp-1", 10));
    assert_eq!(get(&c, &shop, "fp-1"), Some((7, model(10))));
    assert_eq!(get(&c, &shop, "fp-2"), None);
    assert_eq!(get(&c, &key("/work/other"), "fp-1"), None);
    let quick = folder_key(
        &root("/work/shop"),
        Limits::default(),
        &Budget::quick(),
        false,
    );
    assert_eq!(get(&c, &quick, "fp-1"), None);
    // Storing again replaces it.
    assert!(put(&c, &shop, "fp-2", 20));
    assert_eq!(get(&c, &shop, "fp-1"), None);
    assert_eq!(get(&c, &shop, "fp-2"), Some((7, model(20))));
    assert_eq!(block_on(c.folder_keys(&o())).unwrap(), [shop]);
}

#[test]
fn a_folder_entry_of_another_detectors_version_or_unlisted_is_never_returned() {
    let (c, store) = cache();
    let shop = key("/work/shop");
    assert!(put(&c, &shop, "fp", 10));
    let name = folder_document(&shop);
    let body = |detectors: u32, model_detectors: u32| {
        let mut m = model(10);
        m.detectors = model_detectors;
        json!({ "detectors": detectors, "fingerprint": "fp", "filesKept": 7, "model": m })
    };
    // Under this version's name, but made by another version.
    let version = store.version(&name);
    block_on(store.write(
        &name,
        &body(DETECTORS_VERSION + 1, DETECTORS_VERSION),
        version,
        &o(),
    ))
    .unwrap();
    assert_eq!(get(&c, &shop, "fp"), None);
    // A record that says this version over a model of another.
    let version = store.version(&name);
    block_on(store.write(
        &name,
        &body(DETECTORS_VERSION, DETECTORS_VERSION + 1),
        version,
        &o(),
    ))
    .unwrap();
    assert_eq!(get(&c, &shop, "fp"), None);
    // A document that is not a folder entry.
    let version = store.version(&name);
    block_on(store.write(&name, &json!({ "nope": true }), version, &o())).unwrap();
    assert_eq!(get(&c, &shop, "fp"), None);
    // A document that `architecture/folders` does not list is not trusted.
    let other = key("/work/other");
    block_on(store.write(
        &folder_document(&other),
        &body(DETECTORS_VERSION, DETECTORS_VERSION),
        None,
        &o(),
    ))
    .unwrap();
    assert_eq!(get(&c, &other, "fp"), None);
}

#[test]
fn keeps_at_most_two_hundred_fifty_six_folder_entries_evicting_the_oldest() {
    let (c, store) = cache();
    let keys: Vec<String> = (0..=MAX_FOLDERS)
        .map(|i| key(&format!("/work/p{i}")))
        .collect();
    for k in &keys {
        assert!(put(&c, k, "fp", 1));
    }
    let kept = block_on(c.folder_keys(&o())).unwrap();
    assert_eq!(kept.len(), MAX_FOLDERS);
    assert_eq!(kept.first(), keys.get(1));
    assert_eq!(get(&c, &keys[0], "fp"), None);
    assert!(!store.names().contains(&folder_document(&keys[0])));
    assert!(get(&c, &keys[MAX_FOLDERS], "fp").is_some());
}

#[test]
fn keeps_at_most_sixty_four_mebibytes_of_folder_entries_and_refuses_one_over_eight() {
    let (c, store) = cache();
    let big = 7_900_000;
    let keys: Vec<String> = (0..9).map(|i| key(&format!("/work/p{i}"))).collect();
    for k in &keys {
        assert!(put(&c, k, "fp", big));
    }
    let kept = block_on(c.folder_keys(&o())).unwrap();
    assert_eq!(
        kept.len(),
        8,
        "eight entries of 7.9 MB fit in 64 MiB, nine do not"
    );
    assert_eq!(get(&c, &keys[0], "fp"), None);
    assert!(u64::try_from(8 * big).unwrap() <= MAX_FOLDER_BYTES);
    let huge = key("/work/huge");
    assert!(!put(&c, &huge, "fp", 8_400_000));
    assert!(!store.names().contains(&folder_document(&huge)));
}

#[test]
fn a_hit_writes_nothing_and_the_entries_hit_are_evicted_last() {
    let (c, store) = cache();
    let big = 7_900_000;
    let keys: Vec<String> = (0..10).map(|i| key(&format!("/work/p{i}"))).collect();
    for k in &keys[..8] {
        assert!(put(&c, k, "fp", big));
    }
    let before = store.writes().len();
    assert!(get(&c, &keys[0], "fp").is_some());
    assert!(get(&c, &keys[2], "fp").is_some());
    assert!(get(&c, &keys[0], "other").is_none(), "a miss");
    assert_eq!(
        store.writes().len(),
        before,
        "hits and misses write nothing"
    );
    // The next store makes the entries hit the newest, in the order they were hit: the
    // oldest entry not hit is evicted.
    assert!(put(&c, &keys[8], "fp", big));
    let order: Vec<String> = [3, 4, 5, 6, 7, 0, 2, 8]
        .iter()
        .map(|&i| keys[i].clone())
        .collect();
    assert_eq!(block_on(c.folder_keys(&o())).unwrap(), order);
    assert!(!store.names().contains(&folder_document(&keys[1])));
    // The hits were used once: the next store evicts the oldest again.
    assert!(put(&c, &keys[9], "fp", big));
    assert_eq!(get(&c, &keys[3], "fp"), None);
    assert!(get(&c, &keys[0], "fp").is_some());
}

#[test]
fn folder_entries_never_write_the_index_of_commit_models() {
    let (c, store) = cache();
    let shop = key("/work/shop");
    assert!(put(&c, &shop, "fp", 10));
    let other = key("/work/other");
    assert!(put(&c, &other, "fp", 10));
    assert!(get(&c, &shop, "fp").is_some());
    let written = writes(&store);
    assert!(
        !written.iter().any(|n| n == "architecture/index"),
        "{written:?}"
    );
    assert!(!store.names().contains(&"architecture/index".to_owned()));
    // And the commit models never touch the folder entries.
    block_on(c.put("repo", &entry(&oid(1), 10), &o())).unwrap();
    assert_eq!(block_on(c.folder_keys(&o())).unwrap(), [shop, other]);
}

#[test]
fn clear_removes_the_folder_entries_and_their_list() {
    let (c, store) = cache();
    let shop = key("/work/shop");
    assert!(put(&c, &shop, "fp", 10));
    block_on(c.put("repo", &entry(&oid(1), 10), &o())).unwrap();
    assert!(store.names().contains(&"architecture/folders".to_owned()));
    block_on(c.clear(&o())).unwrap();
    assert_eq!(store.names(), Vec::<String>::new());
    assert_eq!(get(&c, &shop, "fp"), None);
}

#[test]
fn a_store_that_fails_fails_the_folder_operations_with_its_error() {
    let (c, store) = cache();
    let shop = key("/work/shop");
    store.fail_next(DocumentStoreOp::Write, ErrorCode::Io);
    assert!(block_on(c.put_folder(&shop, "fp", 1, &model(1), None, &o())).is_err());
    store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
    assert!(block_on(c.folder(&shop, "fp", &o())).is_err());
}

// ------------------------------------------------------------------ failures between steps

/// A store over [`InMemoryDocumentStore`] that records the documents read and makes one write
/// or removal fail with `Cancelled`, as a Stop between two steps of a store leaves it.
struct Halting {
    inner: Arc<InMemoryDocumentStore>,
    reads: std::sync::Mutex<Vec<String>>,
    /// The writes and removals made since [`Halting::fail_at`].
    steps: std::sync::atomic::AtomicUsize,
    /// The step that fails (`usize::MAX`: none).
    fail_at: std::sync::atomic::AtomicUsize,
}

impl Halting {
    fn new(inner: Arc<InMemoryDocumentStore>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            reads: std::sync::Mutex::default(),
            steps: std::sync::atomic::AtomicUsize::new(0),
            fail_at: std::sync::atomic::AtomicUsize::new(usize::MAX),
        })
    }

    /// The `step`-th write or removal from now (from 0) fails.
    fn fail_at(&self, step: usize) {
        use std::sync::atomic::Ordering::SeqCst;
        self.steps.store(0, SeqCst);
        self.fail_at.store(step, SeqCst);
    }

    /// True when this write or removal fails.
    fn halts(&self) -> bool {
        use std::sync::atomic::Ordering::SeqCst;
        self.steps.fetch_add(1, SeqCst) == self.fail_at.load(SeqCst)
    }

    /// How many times the document `name` was read.
    fn reads_of(&self, name: &str) -> usize {
        self.reads
            .lock()
            .unwrap()
            .iter()
            .filter(|n| n.as_str() == name)
            .count()
    }
}

impl DocumentStorePort for Halting {
    fn read<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> gitaverse_kernel::BoxFuture<'a, Result<Option<gitaverse_ports::VersionedDocument>>> {
        self.reads.lock().unwrap().push(name.to_owned());
        self.inner.read(name, opts)
    }

    fn write<'a>(
        &'a self,
        name: &'a str,
        doc: &'a Value,
        expected_version: Option<u64>,
        opts: &'a CallOptions,
    ) -> gitaverse_kernel::BoxFuture<'a, Result<u64>> {
        if self.halts() {
            return Box::pin(std::future::ready(Err(
                gitaverse_kernel::AppError::cancelled(),
            )));
        }
        self.inner.write(name, doc, expected_version, opts)
    }

    fn watch(
        &self,
        name: &str,
        callback: Box<dyn Fn() + Send + Sync>,
    ) -> gitaverse_kernel::Release {
        self.inner.watch(name, callback)
    }

    fn append_line<'a>(
        &'a self,
        name: &'a str,
        line: &'a str,
        opts: &'a CallOptions,
    ) -> gitaverse_kernel::BoxFuture<'a, Result<()>> {
        self.inner.append_line(name, line, opts)
    }

    fn read_lines<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> gitaverse_kernel::BoxFuture<'a, Result<Vec<String>>> {
        self.inner.read_lines(name, opts)
    }

    fn remove<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> gitaverse_kernel::BoxFuture<'a, Result<()>> {
        if self.halts() {
            return Box::pin(std::future::ready(Err(
                gitaverse_kernel::AppError::cancelled(),
            )));
        }
        self.inner.remove(name, opts)
    }
}

/// A cache over a [`Halting`] store over an empty in-memory store.
fn halting() -> (ModelCache, Arc<Halting>, Arc<InMemoryDocumentStore>) {
    let store = Arc::new(InMemoryDocumentStore::new());
    let halting = Halting::new(Arc::clone(&store));
    (
        ModelCache::new(Arc::clone(&halting) as Arc<dyn DocumentStorePort>),
        halting,
        store,
    )
}

#[test]
fn whatever_step_of_a_folder_entry_store_stops_clear_finds_every_document() {
    // The store of one more entry than the list keeps: the oldest entry is removed, the list
    // written, the entry written. Stopped at each of those steps, nothing is left unlisted.
    for step in 0..4 {
        let (c, halting, store) = halting();
        let keys: Vec<String> = (0..=MAX_FOLDERS)
            .map(|i| key(&format!("/work/p{i}")))
            .collect();
        for k in &keys[..MAX_FOLDERS] {
            assert!(put(&c, k, "fp", 1));
        }
        halting.fail_at(step);
        let stored = block_on(c.put_folder(&keys[MAX_FOLDERS], "fp", 7, &model(1), None, &o()));
        assert_eq!(stored.is_ok(), step == 3, "step {step}");
        halting.fail_at(usize::MAX);
        block_on(c.clear(&o())).unwrap();
        assert_eq!(
            store.names(),
            Vec::<String>::new(),
            "stopped at step {step}"
        );
    }
}

#[test]
fn whatever_step_of_a_commit_model_store_stops_clear_finds_every_document() {
    for step in 0..4 {
        let (c, halting, store) = halting();
        for i in 0..MAX_MODELS {
            assert!(block_on(c.put("repo", &entry(&oid(i), 10), &o())).unwrap());
        }
        halting.fail_at(step);
        let stored = block_on(c.put("repo", &entry(&oid(MAX_MODELS), 10), &o()));
        assert_eq!(stored.is_ok(), step == 3, "step {step}");
        halting.fail_at(usize::MAX);
        block_on(c.clear(&o())).unwrap();
        assert_eq!(
            store.names(),
            Vec::<String>::new(),
            "stopped at step {step}"
        );
    }
}

#[test]
fn a_miss_and_the_store_after_it_read_the_entry_once() {
    let (c, halting, _store) = halting();
    let shop = key("/work/shop");
    assert!(put(&c, &shop, "first", 10));
    let name = folder_document(&shop);
    let before = halting.reads_of(&name);
    // A scan whose fingerprint differs: a miss, then a store over the version it found.
    let lookup = block_on(c.folder(&shop, "second", &o())).unwrap();
    assert!(lookup.hit.is_none());
    assert!(lookup.version.is_some());
    assert!(block_on(c.put_folder(&shop, "second", 7, &model(10), lookup.version, &o())).unwrap());
    assert_eq!(
        halting.reads_of(&name) - before,
        1,
        "the entry was read once"
    );
    assert_eq!(get(&c, &shop, "second").map(|(n, _)| n), Some(7));
    // Another writer stored it meanwhile: the store writes over its version.
    assert!(block_on(c.put_folder(&shop, "third", 8, &model(10), lookup.version, &o())).unwrap());
    assert_eq!(get(&c, &shop, "third").map(|(n, _)| n), Some(8));
}
