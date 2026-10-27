//! Port of `search/search-index.test.ts`: queries, providers, `rebuild` and the incremental
//! updates of `SearchIndex` over scripted providers (`support::FakeProvider`) and test sessions
//! (`gitaverse_application_testing::queries::session_of`).
//!
//! TS lets background refreshes run on the event loop; here the index's task set is driven
//! explicitly (`when_idle`, `drive_until`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "tests: assertions"
)]

mod support;

use std::collections::HashSet;
use std::sync::Arc;

use gitaverse_app_search::{
    SEARCH_LIMIT, SearchEntry, SearchIndex, SearchIndexOptions, SearchKind, SearchProvider,
    SearchQueryOptions, search_spec,
};
use gitaverse_application_testing::queries::{QueryTestSession, changed, linear, session_of};
use gitaverse_domain::{ChangeArea, RepoId};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, TimerSource};
use gitaverse_testing::RecordingLogger;
use gitaverse_testing::read_model::{ScenarioBuilder, ScenarioBuilderOptions};
use support::{
    FakeProvider, Gate, cancelled, code, entry, failure, ids, labelled, must, o, run, until,
    while_pending,
};

use SearchKind::{Branch, Command, File, Setting, Tag};

fn index_with(providers: Vec<Arc<dyn SearchProvider>>) -> SearchIndex {
    must(SearchIndex::new(SearchIndexOptions {
        providers,
        ..SearchIndexOptions::default()
    }))
}

fn q(index: &SearchIndex, text: &str) -> Vec<gitaverse_app_search::SearchHit> {
    index.query(text, &SearchQueryOptions::default())
}

fn limit(n: usize) -> SearchQueryOptions {
    SearchQueryOptions {
        limit: Some(n),
        ..SearchQueryOptions::default()
    }
}

fn kinds(k: &[SearchKind]) -> SearchQueryOptions {
    SearchQueryOptions {
        kinds: Some(k.to_vec()),
        ..SearchQueryOptions::default()
    }
}

async fn open(path: &str) -> QueryTestSession {
    let b = ScenarioBuilder::with_options(ScenarioBuilderOptions {
        path: Some(path.into()),
        id: Some(path.into()),
        ..ScenarioBuilderOptions::default()
    });
    session_of(linear(1, Some(b)).build(), None).await
}

async fn loaded(entries: Vec<SearchEntry>, kind: SearchKind) -> SearchIndex {
    let index = SearchIndex::default();
    must(index.register(FakeProvider::new("p", kind, entries).dyn_())).detach();
    index.when_idle().await;
    index
}

fn with_detail(e: SearchEntry, detail: &str, keywords: &[&str]) -> SearchEntry {
    let e = e.with_detail(detail);
    if keywords.is_empty() {
        e
    } else {
        e.with_keywords(keywords.iter().copied())
    }
}

// --- SearchIndex queries -------------------------------------------------------------------------

#[test]
fn is_empty_before_anything_is_registered() {
    let index = SearchIndex::default();
    assert!(q(&index, "x").is_empty());
    assert!(q(&index, "").is_empty());
    assert_eq!(index.size(), 0);
}

#[test]
fn loads_a_global_provider_in_the_background_when_it_is_registered() {
    run(async {
        let p = FakeProvider::new("cmd", Command, vec![entry(Command, "a.b")]);
        let index = SearchIndex::default();
        must(index.register(p.dyn_())).detach();
        index.when_idle().await;
        let calls = p.calls();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].is_none());
        assert_eq!(ids(&q(&index, "ab")), ["a.b"]);
        assert_eq!(index.size_of(Command), 1);
        assert_eq!(index.size_of(File), 0);
    });
}

#[test]
fn returns_hits_with_score_and_label_ranges() {
    run(async {
        let index = loaded(
            vec![entry(Command, "branch.create").with_detail("ref")],
            Command,
        )
        .await;
        let hits = q(&index, "bcr");
        let hit = &hits[0];
        assert_eq!(hit.entry.kind, Command);
        assert_eq!(hit.entry.id, "branch.create");
        assert_eq!(hit.entry.label, "branch.create");
        assert!(hit.score > 0);
        assert_eq!(hit.ranges, [(0, 1), (7, 9)]);
    });
}

#[test]
fn ranks_by_score_then_kind_label_length_label_and_id_whatever_the_insertion_order() {
    run(async {
        let all = vec![
            entry(Command, "sync"),
            entry(Branch, "sync"),
            entry(Tag, "sync"),
            entry(File, "sync"),
            entry(Command, "sync-all"),
            entry(Command, "async"),
            entry(Command, "Sync2"),
            labelled(Command, "sync", "sync"),
        ];
        let expected = ["command:sync", "branch:sync", "tag:sync", "file:sync"];
        let mut reversed = all.clone();
        reversed.reverse();
        let mut rotated = all[3..].to_vec();
        rotated.extend_from_slice(&all[..3]);
        let mut results = HashSet::new();
        for order in [all.clone(), reversed, rotated] {
            let index = SearchIndex::default();
            for kind in [Command, Branch, Tag, File] {
                let entries = order.iter().filter(|e| e.kind == kind).cloned().collect();
                must(index.register(FakeProvider::new(kind.as_str(), kind, entries).dyn_()))
                    .detach();
            }
            index.when_idle().await;
            let hits: Vec<String> = index
                .query("sync", &limit(100))
                .iter()
                .map(|h| format!("{}:{}", h.entry.kind, h.entry.id))
                .collect();
            assert_eq!(hits[..4], expected);
            results.insert(hits);
        }
        assert_eq!(results.len(), 1);
    });
}

#[test]
fn breaks_exact_ties_by_label_then_id() {
    run(async {
        let index = loaded(
            vec![
                labelled(Command, "b", "same"),
                labelled(Command, "a", "same"),
                labelled(Command, "c", "same"),
            ],
            Command,
        )
        .await;
        assert_eq!(ids(&q(&index, "same")), ["a", "b", "c"]);
    });
}

#[test]
fn lists_in_kind_then_alphabetical_order_for_an_empty_query() {
    run(async {
        let index = SearchIndex::default();
        must(index.register(
            FakeProvider::new("f", File, vec![entry(File, "b"), entry(File, "a")]).dyn_(),
        ))
        .detach();
        must(index.register(FakeProvider::new("c", Command, vec![entry(Command, "z")]).dyn_()))
            .detach();
        index.when_idle().await;
        assert_eq!(ids(&q(&index, "")), ["z", "a", "b"]);
        assert_eq!(ids(&q(&index, "   ")), ["z", "a", "b"]);
        assert_eq!(q(&index, "")[0].score, 0);
    });
}

#[test]
fn applies_limit_with_a_default_a_floor_and_a_ceiling() {
    run(async {
        let many = (0..1500).map(|i| entry(File, &format!("f{i}"))).collect();
        let index = loaded(many, File).await;
        assert_eq!(q(&index, "f").len(), SEARCH_LIMIT.default);
        assert_eq!(index.query("f", &limit(7)).len(), 7);
        assert_eq!(index.query("f", &limit(0)).len(), 1);
        assert_eq!(index.query("f", &limit(99_999)).len(), SEARCH_LIMIT.max);
        // TS `Infinity`; negative, fractional and NaN limits do not exist for `usize`.
        assert_eq!(index.query("f", &limit(usize::MAX)).len(), SEARCH_LIMIT.max);
        // The limited list is the prefix of the longer list.
        assert_eq!(
            ids(&index.query("f", &limit(5))),
            ids(&index.query("f", &limit(50)))[..5]
        );
    });
}

#[test]
fn filters_by_kind() {
    run(async {
        let index = index_with(vec![
            FakeProvider::new("b", Branch, vec![entry(Branch, "main")]).dyn_(),
            FakeProvider::new("t", Tag, vec![entry(Tag, "main-tag")]).dyn_(),
        ]);
        index.when_idle().await;
        assert_eq!(ids(&index.query("main", &kinds(&[Tag]))), ["main-tag"]);
        assert_eq!(
            ids(&index.query("main", &kinds(&[Tag, Branch]))),
            ["main", "main-tag"]
        );
        assert!(index.query("main", &kinds(&[])).is_empty());
    });
}

#[test]
fn filters_with_a_specification() {
    run(async {
        let index = index_with(vec![
            FakeProvider::new("b", Branch, vec![entry(Branch, "main")]).dyn_(),
            FakeProvider::new("t", Tag, vec![entry(Tag, "main-tag")]).dyn_(),
        ]);
        index.when_idle().await;
        let not_branch = SearchQueryOptions {
            filter: Some(search_spec::not(search_spec::kind_is([Branch]))),
            ..SearchQueryOptions::default()
        };
        assert_eq!(ids(&index.query("main", &not_branch)), ["main-tag"]);
        let tag_suffix = SearchQueryOptions {
            filter: Some(search_spec::and([
                search_spec::kind_is([Tag]),
                search_spec::spec(|e: &SearchEntry| e.id.ends_with("tag")),
            ])),
            ..SearchQueryOptions::default()
        };
        assert_eq!(ids(&index.query("main", &tag_suffix)), ["main-tag"]);
    });
}

#[test]
fn matches_several_words_in_any_order_case_insensitively() {
    run(async {
        let index = loaded(
            vec![
                labelled(Command, "git.push", "Git: Push"),
                labelled(Command, "git.pull", "Git: Pull"),
            ],
            Command,
        )
        .await;
        assert_eq!(ids(&q(&index, "PUSH git")), ["git.push"]);
        assert_eq!(ids(&q(&index, "git pu")), ["git.pull", "git.push"]);
        assert!(q(&index, "git nothing").is_empty());
    });
}

#[test]
fn matches_detail_and_keywords_after_the_label_with_a_lower_score_and_no_label_ranges() {
    run(async {
        let index = loaded(
            vec![
                with_detail(
                    labelled(Command, "a", "Alpha"),
                    "remote operation",
                    &["sync"],
                ),
                labelled(Command, "b", "remote"),
            ],
            Command,
        )
        .await;
        let hits = q(&index, "remote");
        assert_eq!(ids(&hits), ["b", "a"]);
        assert!(hits[0].score > hits[1].score);
        assert!(hits[1].ranges.is_empty());
        assert_eq!(ids(&q(&index, "sync")), ["a"]);
        // One word in the label, one in the detail.
        let mixed = q(&index, "alp sync");
        assert_eq!(ids(&mixed), ["a"]);
        assert_eq!(mixed[0].ranges, [(0, 3)]);
        assert!(q(&index, "alp nothing").is_empty());
    });
}

#[test]
fn handles_unicode_crlf_and_huge_labels() {
    run(async {
        let huge = "x".repeat(10_000);
        let index = loaded(
            vec![
                entry(File, "dir/日本語.txt"),
                entry(File, "café.md"),
                entry(File, "nai\u{308}ve.md"),
                entry(File, "crlf\r\nname"),
                entry(File, &huge),
            ],
            File,
        )
        .await;
        assert_eq!(ids(&q(&index, "日本")), ["dir/日本語.txt"]);
        assert_eq!(ids(&q(&index, "café")), ["café.md"]);
        // Composed and decomposed spellings are the same text (NFC) in queries and labels.
        assert_eq!(ids(&q(&index, "cafe\u{301}")), ["caf\u{e9}.md"]);
        assert_eq!(ids(&q(&index, "na\u{ef}ve")), ["nai\u{308}ve.md"]);
        assert_eq!(q(&index, "na\u{ef}ve")[0].entry.label, "na\u{ef}ve.md");
        assert_eq!(ids(&q(&index, "crlfname")), ["crlf\r\nname"]);
        assert_eq!(ids(&q(&index, "xxx")), [huge]);
        assert!(q(&index, &"q".repeat(10_000)).is_empty());
    });
}

#[test]
fn is_case_insensitive_for_the_query_and_the_entry() {
    run(async {
        let index = loaded(vec![entry(File, "README.md")], File).await;
        assert_eq!(ids(&q(&index, "readme")), ["README.md"]);
        assert_eq!(ids(&q(&index, "README")), ["README.md"]);
    });
}

#[test]
fn drops_duplicate_ids_of_one_provider_first_wins() {
    run(async {
        let index = loaded(
            vec![
                labelled(Command, "x", "first"),
                labelled(Command, "x", "second"),
            ],
            Command,
        )
        .await;
        assert_eq!(index.size(), 1);
        assert_eq!(q(&index, "")[0].entry.label, "first");
    });
}

#[test]
fn stamps_the_provider_kind_on_its_entries() {
    run(async {
        let index = loaded(vec![entry(File, "x")], Command).await;
        assert_eq!(q(&index, "x")[0].entry.kind, Command);
    });
}

#[test]
fn truncates_an_oversized_provider_list_and_warns() {
    let logger = RecordingLogger::new();
    let _guard = logger.install();
    run(async {
        let index = must(SearchIndex::new(SearchIndexOptions {
            max_entries_per_segment: Some(3),
            ..SearchIndexOptions::default()
        }));
        let entries = (0..10).map(|i| entry(File, &format!("f{i}"))).collect();
        must(index.register(FakeProvider::new("p", File, entries).dyn_())).detach();
        index.when_idle().await;
        assert_eq!(index.size(), 3);
    });
    assert!(!logger.find("search segment truncated").is_empty());
}

// --- SearchIndex providers -----------------------------------------------------------------------

#[test]
fn rejects_a_second_provider_with_the_same_name() {
    let index = SearchIndex::default();
    must(index.register(FakeProvider::new("p", Command, vec![]).dyn_())).detach();
    let second = index.register(FakeProvider::new("p", Tag, vec![]).dyn_());
    assert_eq!(code(second), ErrorCode::Internal);
}

#[test]
fn removes_a_provider_and_its_entries_on_release_allowing_re_registration() {
    run(async {
        let index = SearchIndex::default();
        let r =
            must(index.register(FakeProvider::new("p", Command, vec![entry(Command, "x")]).dyn_()));
        index.when_idle().await;
        assert_eq!(index.size(), 1);
        // `release` consumes the guard: releasing twice cannot be written (TS: idempotent).
        r.release();
        assert_eq!(index.size(), 0);
        let again =
            must(index.register(FakeProvider::new("p", Command, vec![entry(Command, "y")]).dyn_()));
        index.when_idle().await;
        assert_eq!(ids(&q(&index, "")), ["y"]);
        // Dropping the guard releases as well.
        drop(again);
        assert_eq!(index.size(), 0);
    });
}

#[test]
fn refreshes_a_global_provider_when_it_reports_a_change_and_stops_after_release() {
    run(async {
        let p = FakeProvider::new("p", Setting, vec![entry(Setting, "a")]);
        let index = SearchIndex::default();
        let r = must(index.register(p.dyn_()));
        index.when_idle().await;
        assert_eq!(p.listeners(), 1);
        p.set_entries(vec![entry(Setting, "a"), entry(Setting, "b")]);
        p.fire();
        index.when_idle().await;
        assert_eq!(ids(&q(&index, "")), ["a", "b"]);
        r.release();
        assert_eq!(p.listeners(), 0);
    });
}

#[test]
fn applies_the_latest_data_when_changes_arrive_during_a_refresh_one_extra_run() {
    run(async {
        let p = FakeProvider::new("p", Setting, vec![entry(Setting, "v1")]);
        let g = Gate::new();
        p.set_gate(Some(Arc::clone(&g)));
        let index = index_with(vec![p.dyn_()]);
        index.drive_until(until(|| p.call_count() == 1)).await;
        assert_eq!(p.call_count(), 1);
        // Three changes while the first listing is in flight.
        p.set_entries(vec![entry(Setting, "v2")]);
        p.fire();
        p.fire();
        p.fire();
        p.set_gate(None);
        g.open();
        index.when_idle().await;
        assert_eq!(ids(&q(&index, "")), ["v2"]);
        assert_eq!(p.call_count(), 2);
    });
}

#[test]
fn keeps_the_previous_entries_when_a_refresh_fails_and_logs_it() {
    let logger = RecordingLogger::new();
    let _guard = logger.install();
    run(async {
        let p = FakeProvider::new("p", Setting, vec![entry(Setting, "old")]);
        let index = index_with(vec![p.dyn_()]);
        index.when_idle().await;
        p.fail_with(Some(failure()));
        p.set_entries(vec![entry(Setting, "new")]);
        p.fire();
        index.when_idle().await;
        assert_eq!(ids(&q(&index, "")), ["old"]);
        assert!(!logger.find("search refresh failed").is_empty());
        p.fail_with(None);
        p.fire();
        index.when_idle().await;
        assert_eq!(ids(&q(&index, "")), ["new"]);
    });
}

#[test]
fn survives_a_provider_that_throws() {
    let logger = RecordingLogger::new();
    let _guard = logger.install();
    run(async {
        let bad = FakeProvider::new("bad", Setting, vec![]);
        bad.throw_with(Some("defect"));
        let good = FakeProvider::new("good", Command, vec![entry(Command, "ok")]);
        let index = index_with(vec![bad.dyn_(), good.dyn_()]);
        index.when_idle().await;
        assert_eq!(ids(&q(&index, "")), ["ok"]);
        let r = must(index.rebuild(None, &o()).await);
        let failures: Vec<(String, ErrorCode)> = r
            .failures
            .iter()
            .map(|f| (f.provider.clone(), f.error.code()))
            .collect();
        assert_eq!(failures, [("bad".to_owned(), ErrorCode::Internal)]);
    });
    assert!(!logger.find("search provider threw").is_empty());
}

#[test]
fn ignores_a_listing_that_finishes_after_its_provider_was_released() {
    run(async {
        let p = FakeProvider::new("p", Command, vec![entry(Command, "x")]);
        let g = Gate::new();
        p.set_gate(Some(Arc::clone(&g)));
        let index = SearchIndex::default();
        let r = must(index.register(p.dyn_()));
        index.drive_until(until(|| p.call_count() == 1)).await;
        r.release();
        g.open();
        index.when_idle().await;
        assert_eq!(index.size(), 0);
    });
}

// --- SearchIndex.rebuild -------------------------------------------------------------------------

#[test]
fn refreshes_global_providers_and_reports_counts() {
    run(async {
        let p = FakeProvider::new("p", Command, vec![entry(Command, "a")]);
        let index = index_with(vec![p.dyn_()]);
        index.when_idle().await;
        p.set_entries(vec![entry(Command, "a"), entry(Command, "b")]);
        let r = must(index.rebuild(None, &o()).await);
        assert_eq!(r.entries, 2);
        assert!(r.failures.is_empty());
        assert_eq!(ids(&q(&index, "")), ["a", "b"]);
    });
}

#[test]
fn lists_repository_providers_only_for_the_given_session_tagging_entries_with_its_id() {
    run(async {
        let s = open("/repo").await;
        let p = FakeProvider::repo("r", File, None, vec![entry(File, "a.ts")]);
        let index = index_with(vec![p.dyn_()]);
        index.when_idle().await;
        assert_eq!(p.call_count(), 0);
        assert!(q(&index, "").is_empty());
        let r = must(index.rebuild(Some(s.core()), &o()).await);
        assert_eq!(r.entries, 1);
        let calls = p.calls();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].as_ref().is_some_and(|c| c.same_session(s.core())));
        assert_eq!(q(&index, "a")[0].entry.repo.as_ref(), Some(&s.id));
        drop(index);
        s.dispose().await;
    });
}

#[test]
fn keeps_entries_of_repositories_apart_and_honours_the_repo_context() {
    run(async {
        let a = open("/repo-a").await;
        let b = open("/repo-b").await;
        assert_ne!(a.id, b.id);
        let p = FakeProvider::repo("r", File, None, vec![entry(File, "x.ts")]);
        let g = FakeProvider::new("g", Command, vec![entry(Command, "x.cmd")]);
        let index = index_with(vec![p.dyn_(), g.dyn_()]);
        must(index.rebuild(Some(a.core()), &o()).await);
        must(index.rebuild(Some(b.core()), &o()).await);
        let pairs = |hits: Vec<gitaverse_app_search::SearchHit>| -> Vec<(String, Option<RepoId>)> {
            hits.into_iter()
                .map(|h| (h.entry.id, h.entry.repo))
                .collect()
        };
        assert_eq!(
            pairs(q(&index, "x")),
            [
                ("x.cmd".to_owned(), None),
                ("x.ts".to_owned(), Some(a.id.clone())),
                ("x.ts".to_owned(), Some(b.id.clone())),
            ]
        );
        let in_a = SearchQueryOptions {
            repo: Some(a.id.clone()),
            ..SearchQueryOptions::default()
        };
        assert_eq!(
            pairs(index.query("x", &in_a)),
            [
                ("x.cmd".to_owned(), None),
                ("x.ts".to_owned(), Some(a.id.clone())),
            ]
        );
        drop(index);
        a.dispose().await;
        b.dispose().await;
    });
}

#[test]
fn reports_a_failing_provider_keeps_its_entries_and_still_refreshes_the_others() {
    run(async {
        let a = FakeProvider::new("a", Command, vec![entry(Command, "a1")]);
        let b = FakeProvider::new("b", Setting, vec![entry(Setting, "b1")]);
        let index = index_with(vec![a.dyn_(), b.dyn_()]);
        index.when_idle().await;
        a.set_entries(vec![entry(Command, "a2")]);
        b.fail_with(Some(failure()));
        b.set_entries(vec![entry(Setting, "b2")]);
        let r = must(index.rebuild(None, &o()).await);
        assert_eq!(r.failures.len(), 1);
        assert_eq!(r.failures[0].provider, "b");
        assert_eq!(r.failures[0].error.code(), ErrorCode::GitFailed);
        assert_eq!(r.entries, 1);
        assert_eq!(ids(&q(&index, "")), ["a2", "b1"]);
    });
}

#[test]
fn fails_with_cancelled_when_the_signal_is_already_aborted_without_listing() {
    run(async {
        let p = FakeProvider::new("p", Command, vec![]);
        let index = index_with(vec![p.dyn_()]);
        index.when_idle().await;
        let before = p.call_count();
        assert_eq!(
            code(index.rebuild(None, &cancelled()).await),
            ErrorCode::Cancelled
        );
        assert_eq!(p.call_count(), before);
    });
}

#[test]
fn cancels_a_running_listing_and_keeps_the_previous_entries() {
    run(async {
        let p = FakeProvider::new("p", Command, vec![entry(Command, "old")]);
        let index = index_with(vec![p.dyn_()]);
        index.when_idle().await;
        p.set_entries(vec![entry(Command, "new")]);
        let g = Gate::new();
        p.set_gate(Some(Arc::clone(&g)));
        let c = CancellationToken::new();
        let opts = CallOptions::with_cancel(c.clone());
        let r = while_pending(index.rebuild(None, &opts), async { c.cancel() }).await;
        assert_eq!(code(r), ErrorCode::Cancelled);
        assert_eq!(p.aborted(), 1);
        assert_eq!(ids(&q(&index, "")), ["old"]);
    });
}

#[test]
fn times_out_with_timeout_when_a_clock_is_given() {
    run(async {
        let s = open("/repo").await;
        let p = FakeProvider::new("p", Command, vec![]);
        let index = must(SearchIndex::new(SearchIndexOptions {
            providers: vec![p.dyn_()],
            clock: Some(Arc::new(s.clock.clone()) as Arc<dyn TimerSource>),
            ..SearchIndexOptions::default()
        }));
        index.when_idle().await;
        let g = Gate::new();
        p.set_gate(Some(Arc::clone(&g)));
        let opts = CallOptions {
            timeout: Some(std::time::Duration::from_millis(1000)),
            ..CallOptions::default()
        };
        let clock = s.clock.clone();
        let r = while_pending(index.rebuild(None, &opts), async move {
            clock.advance_ms(1001);
        })
        .await;
        assert_eq!(code(r), ErrorCode::Timeout);
        g.open();
        drop(index);
        s.dispose().await;
    });
}

#[test]
fn includes_changes_that_happened_before_the_rebuild() {
    run(async {
        let p = FakeProvider::new("p", Command, vec![entry(Command, "a")]);
        let g = Gate::new();
        p.set_gate(Some(Arc::clone(&g)));
        let index = index_with(vec![p.dyn_()]);
        index.drive_until(until(|| p.call_count() == 1)).await;
        p.set_entries(vec![entry(Command, "b")]);
        p.set_gate(None);
        let gate = Arc::clone(&g);
        let r = while_pending(index.rebuild(None, &o()), async move { gate.open() }).await;
        must(r);
        assert_eq!(ids(&q(&index, "")), ["b"]);
    });
}

#[test]
fn shares_one_listing_between_concurrent_rebuilds() {
    run(async {
        let p = FakeProvider::new("p", Command, vec![entry(Command, "a")]);
        let index = index_with(vec![p.dyn_()]);
        index.when_idle().await;
        let before = p.call_count();
        let g = Gate::new();
        p.set_gate(Some(Arc::clone(&g)));
        let o1 = o();
        let o2 = o();
        let both = futures_lite::future::zip(index.rebuild(None, &o1), index.rebuild(None, &o2));
        let gate = Arc::clone(&g);
        let (one, two) = while_pending(both, async move { gate.open() }).await;
        must(one);
        must(two);
        assert!(p.call_count() - before <= 2);
    });
}

// --- incremental updates on repo.changed ---------------------------------------------------------

struct Setup {
    s: QueryTestSession,
    refs: Arc<FakeProvider>,
    files: Arc<FakeProvider>,
    any: Arc<FakeProvider>,
    index: SearchIndex,
}

async fn setup() -> Setup {
    let s = open("/repo").await;
    let refs = FakeProvider::repo(
        "refs",
        Branch,
        Some(&[ChangeArea::Refs]),
        vec![entry(Branch, "main")],
    );
    let files = FakeProvider::repo(
        "files",
        File,
        Some(&[ChangeArea::Head]),
        vec![entry(File, "a.ts")],
    );
    let any = FakeProvider::repo("any", Tag, None, vec![entry(Tag, "v1")]);
    let index = index_with(vec![refs.dyn_(), files.dyn_(), any.dyn_()]);
    must(index.rebuild(Some(s.core()), &o()).await);
    Setup {
        s,
        refs,
        files,
        any,
        index,
    }
}

#[test]
fn refreshes_only_the_providers_whose_areas_changed_and_those_without_areas() {
    run(async {
        let Setup {
            s,
            refs,
            files,
            any,
            index,
        } = setup().await;
        let base = [refs.call_count(), files.call_count(), any.call_count()];
        refs.set_entries(vec![entry(Branch, "main"), entry(Branch, "topic")]);
        changed(s.core(), &[ChangeArea::Refs]);
        index.when_idle().await;
        assert_eq!(ids(&q(&index, "topic")), ["topic"]);
        assert_eq!(refs.call_count(), base[0] + 1);
        assert_eq!(files.call_count(), base[1]);
        assert_eq!(any.call_count(), base[2] + 1);
        drop(index);
        s.dispose().await;
    });
}

#[test]
fn picks_up_new_files_on_head_changes_and_ignores_unrelated_areas() {
    run(async {
        let Setup {
            s, files, index, ..
        } = setup().await;
        files.set_entries(vec![entry(File, "a.ts"), entry(File, "b.ts")]);
        changed(s.core(), &[ChangeArea::Worktree, ChangeArea::Index]);
        index.when_idle().await;
        assert!(q(&index, "b.ts").is_empty());
        changed(s.core(), &[ChangeArea::Head]);
        index.when_idle().await;
        assert_eq!(ids(&q(&index, "b.ts")), ["b.ts"]);
        drop(index);
        s.dispose().await;
    });
}

#[test]
fn removes_entries_that_disappeared() {
    run(async {
        let Setup { s, refs, index, .. } = setup().await;
        refs.set_entries(vec![]);
        changed(s.core(), &[ChangeArea::Refs]);
        index.when_idle().await;
        assert!(q(&index, "main").is_empty());
        drop(index);
        s.dispose().await;
    });
}

#[test]
fn coalesces_a_burst_of_changes_into_the_latest_state() {
    run(async {
        let Setup { s, refs, index, .. } = setup().await;
        let before = refs.call_count();
        for i in 0..20 {
            refs.set_entries(vec![entry(Branch, &format!("b{i}"))]);
            changed(s.core(), &[ChangeArea::Refs]);
        }
        index.when_idle().await;
        let all = ids(&q(&index, ""));
        assert!(all.contains(&"b19".to_owned()));
        let stale: Vec<&String> = all
            .iter()
            .filter(|x| x.starts_with('b') && x.as_str() != "b19")
            .collect();
        assert!(stale.is_empty(), "{stale:?}");
        assert!(refs.call_count() - before < 20);
        drop(index);
        s.dispose().await;
    });
}

#[test]
fn stops_following_a_released_session_but_keeps_its_entries_forget_drops_them() {
    run(async {
        let Setup { s, refs, index, .. } = setup().await;
        index.attach(s.core()).release();
        refs.set_entries(vec![entry(Branch, "late")]);
        changed(s.core(), &[ChangeArea::Refs]);
        index.when_idle().await;
        assert!(q(&index, "late").is_empty());
        assert_eq!(q(&index, "main").len(), 1);
        index.forget(&s.id);
        assert!(q(&index, "main").is_empty());
        assert!(q(&index, "a.ts").is_empty());
        drop(index);
        s.dispose().await;
    });
}

#[test]
fn forget_stops_updates_and_drops_late_results() {
    run(async {
        let Setup { s, refs, index, .. } = setup().await;
        let g = Gate::new();
        refs.set_gate(Some(Arc::clone(&g)));
        let before = refs.call_count();
        changed(s.core(), &[ChangeArea::Refs]);
        index
            .drive_until(until(|| refs.call_count() > before))
            .await;
        index.forget(&s.id);
        g.open();
        index.when_idle().await;
        assert_eq!(index.size(), 0);
        drop(index);
        s.dispose().await;
    });
}

#[test]
fn attach_is_idempotent_per_session_and_a_new_provider_is_listed_for_attached_sessions() {
    run(async {
        let Setup { s, refs, index, .. } = setup().await;
        // Both guards are of the one attachment (TS: the same `Release`).
        let r1 = index.attach(s.core());
        let r2 = index.attach(s.core());
        let later = FakeProvider::repo("later", Tag, None, vec![entry(Tag, "later")]);
        must(index.register(later.dyn_())).detach();
        index.when_idle().await;
        assert_eq!(ids(&q(&index, "later")), ["later"]);
        let calls = later.calls();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].as_ref().is_some_and(|c| c.same_session(s.core())));
        // Releasing the second guard ends the attachment the first one also names.
        r2.release();
        refs.set_entries(vec![entry(Branch, "after")]);
        changed(s.core(), &[ChangeArea::Refs]);
        index.when_idle().await;
        assert!(q(&index, "after").is_empty());
        drop(r1);
        drop(index);
        s.dispose().await;
    });
}

#[test]
fn survives_a_session_whose_events_were_cleared_by_dispose() {
    run(async {
        let Setup { s, refs, index, .. } = setup().await;
        s.dispose().await;
        refs.set_entries(vec![entry(Branch, "zzz")]);
        changed(s.core(), &[ChangeArea::Refs]);
        index.when_idle().await;
        assert!(q(&index, "zzz").is_empty());
    });
}

#[test]
fn dispose_cancels_a_running_background_listing() {
    run(async {
        let index = SearchIndex::default();
        let p = FakeProvider::new("p", Command, vec![entry(Command, "a")]);
        p.set_gate(Some(Gate::new()));
        must(index.register(p.dyn_())).detach();
        index.drive_until(until(|| p.call_count() == 1)).await;
        assert_eq!(p.call_count(), 1);
        index.dispose();
        index.when_idle().await;
        assert_eq!(p.aborted(), 1);
        assert_eq!(index.size(), 0);
    });
}

#[test]
fn dispose_drops_everything_and_ignores_later_triggers() {
    run(async {
        let Setup { s, refs, index, .. } = setup().await;
        index.dispose();
        index.dispose();
        assert_eq!(index.size(), 0);
        refs.set_entries(vec![entry(Branch, "zzz")]);
        changed(s.core(), &[ChangeArea::Refs]);
        index.when_idle().await;
        assert_eq!(index.size(), 0);
        assert_eq!(refs.listeners(), 0);
        let late =
            index.register(FakeProvider::new("n", Command, vec![entry(Command, "q")]).dyn_());
        must(late).detach();
        index.when_idle().await;
        assert_eq!(index.size(), 0);
        drop(index);
        s.dispose().await;
    });
}
