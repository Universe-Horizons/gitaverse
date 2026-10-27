//! Port of the `SearchIndex properties` of `search/search.prop.test.ts` (the `groupAuthors`
//! properties are in `src/author_index/props.rs`). 100 cases each, as in TS (`numRuns: 100`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

mod support;

use std::collections::HashSet;

use gitaverse_app_search::{
    SEARCH_KINDS, SearchEntry, SearchIndex, SearchKind, SearchQueryOptions,
};
use proptest::prelude::*;
use support::{FakeProvider, labelled, must};

fn kind() -> impl Strategy<Value = SearchKind> {
    proptest::sample::select(SEARCH_KINDS.to_vec())
}

fn label() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9 ./_-]{1,12}"
}

/// Ids are unique per kind (the index keeps the first of equal ids).
fn entries() -> impl Strategy<Value = Vec<SearchEntry>> {
    proptest::collection::vec((kind(), label(), label()), 0..=25).prop_map(|list| {
        let mut seen = HashSet::new();
        list.into_iter()
            .filter(|(k, id, _)| seen.insert((*k, id.clone())))
            .map(|(k, id, l)| labelled(k, &id, &l))
            .collect()
    })
}

fn build(list: &[SearchEntry]) -> SearchIndex {
    let index = SearchIndex::default();
    for k in SEARCH_KINDS {
        let mine = list.iter().filter(|e| e.kind == k).cloned().collect();
        must(index.register(FakeProvider::new(k.as_str(), k, mine).dyn_())).detach();
    }
    smol::block_on(index.when_idle());
    index
}

fn limit(n: usize) -> SearchQueryOptions {
    SearchQueryOptions {
        limit: Some(n),
        ..SearchQueryOptions::default()
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    #[test]
    fn gives_the_same_ranking_whatever_the_entry_order(list in entries(), q in label()) {
        let a = build(&list);
        let mut reversed = list.clone();
        reversed.reverse();
        let b = build(&reversed);
        let key = |index: &SearchIndex| -> Vec<String> {
            index
                .query(&q, &limit(1000))
                .iter()
                .map(|h| format!("{}|{}|{}", h.entry.kind, h.entry.id, h.score))
                .collect()
        };
        prop_assert_eq!(key(&a), key(&b));
    }

    #[test]
    fn returns_a_score_ordered_prefix_for_any_limit(
        list in entries(),
        q in label(),
        n in 1usize..=30,
    ) {
        let index = build(&list);
        let all = index.query(&q, &limit(1000));
        let some = index.query(&q, &limit(n));
        prop_assert_eq!(&some[..], &all[..n.min(all.len())]);
        for pair in all.windows(2) {
            prop_assert!(pair[0].score >= pair[1].score);
        }
    }

    #[test]
    fn finds_every_entry_by_its_own_label_and_by_its_id(list in entries()) {
        let index = build(&list);
        for e in &list {
            let Some(word) = e.label.split_whitespace().next() else {
                continue;
            };
            let hits = index.query(
                word,
                &SearchQueryOptions {
                    kinds: Some(vec![e.kind]),
                    limit: Some(1000),
                    ..SearchQueryOptions::default()
                },
            );
            prop_assert!(hits.iter().any(|h| h.entry.id == e.id));
        }
    }
}
