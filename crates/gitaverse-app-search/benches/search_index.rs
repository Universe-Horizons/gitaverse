//! Benchmarks (B) of `SearchIndex` on 100 000 repository paths, port of
//! `search/search-index.bench.ts` (never asserted in unit tests): building the index and typical
//! palette queries. Target: a query below 50 ms. Prints one `gitaverse-bench` protocol line per
//! benchmark (`cargo xtask bench -p gitaverse-app-search`).
//!
//! TS feeds the index with the test `FakeProvider`; here the production `list_provider` over the
//! same entries does (the bench cannot reach the test support module).

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "benchmark setup")]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_app_search::{
    ListEntries, ListProviderOptions, SearchEntry, SearchIndex, SearchKind, SearchQueryOptions,
    list_provider,
};
use gitaverse_test_support::bench::{Bench, selected};

const TOTAL: usize = 100_000;

fn paths() -> Vec<String> {
    let dirs = [
        "src",
        "lib",
        "packages/core",
        "packages/ui",
        "docs/guide",
        "test/unit",
        "test/e2e",
    ];
    (0..TOTAL)
        .map(|i| {
            let d = dirs[i % dirs.len()];
            let ext = if i % 3 == 0 { "ts" } else { "tsx" };
            format!("{d}/module-{}/component{i}.{ext}", i % 997)
        })
        .collect()
}

fn build(entries: &Arc<Vec<SearchEntry>>) -> SearchIndex {
    let index = SearchIndex::default();
    let shared = Arc::clone(entries);
    index
        .register(list_provider(ListProviderOptions {
            name: "files".to_owned(),
            kind: SearchKind::File,
            entries: ListEntries::Sync(Arc::new(move |_| shared.as_ref().clone())),
            subscribe: None,
        }))
        .unwrap()
        .detach();
    smol::block_on(index.when_idle());
    index
}

fn main() -> std::io::Result<()> {
    let args = gitaverse_test_support::bench::args();
    let mut out = std::io::stdout().lock();
    let entries: Arc<Vec<SearchEntry>> = Arc::new(
        paths()
            .into_iter()
            .map(|p| SearchEntry::new(SearchKind::File, p.clone(), p))
            .collect(),
    );
    let index = build(&entries);

    let name = "search/SearchIndex over 100k paths: build (list + store)";
    if selected(name, &args) {
        Bench::new(name).iterations(3).run(&mut out, || {
            let i = build(&entries);
            let size = i.size();
            i.dispose();
            size
        })?;
    }

    let opts = SearchQueryOptions {
        limit: Some(50),
        ..SearchQueryOptions::default()
    };
    for q in ["a", "src", "comp1234", "pkgui", "e2e c99", "zzzz"] {
        let name = format!("search/SearchIndex over 100k paths: query \"{q}\" (target < 50 ms)");
        if selected(&name, &args) {
            Bench::new(name)
                .target(Duration::from_millis(50))
                .run(&mut out, || index.query(q, &opts).len())?;
        }
    }
    Ok(())
}
