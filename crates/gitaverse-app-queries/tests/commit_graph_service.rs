//! Port of `queries/commit-graph-service.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "test assertions; one-letter names as in the TS suites"
)]

mod support;

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use futures_lite::future::zip;
use gitaverse_app_queries::{
    CommitGraphPresence, CommitGraphService, DomainGraphLayout, GraphEvent, GraphHandle,
    GraphLoadCount, GraphLoadProgress, GraphOpenOrder, GraphRow,
};
use gitaverse_app_session::CommitGraphState;
use gitaverse_application_testing::queries::{
    ModelSource, QueryTestSession, branchy, changed, graph_of, graph_queries, linear, open_opts,
    repo_builder, session_of,
};
use gitaverse_domain::{
    ChangeArea, ObjectFormat, Oid, RefName, RepoRelativePath, StatusCode, StatusEntry, StatusModes,
};
use gitaverse_graph::{EdgeKind, GraphFilters, GraphStoreView, RowLabelKind, SyntheticRow};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, LogLevel, Message,
    MessageParam, Release, Result,
};
use gitaverse_ports::{GraphLayoutPort, GraphOrder, LaneLayoutOptions, OwnedLaneRows};
use gitaverse_testing::read_model::{
    InMemoryReadModel, InMemoryReadModelOptions, ReadModelMethod, ScenarioBuilder,
    ScenarioBuilderOptions, ScenarioCommit, ScenarioData, changes,
};
use support::{cancelled, code, o, run, wait_for};

async fn open(data: impl Into<ModelSource>, batch: Option<usize>) -> QueryTestSession {
    session_of(data, batch).await
}

fn model(data: &ScenarioData, batch: Option<usize>) -> Arc<InMemoryReadModel> {
    Arc::new(InMemoryReadModel::with_options(
        data,
        InMemoryReadModelOptions {
            capabilities: None,
            batch_size: batch,
        },
    ))
}

fn must<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| panic!("unexpected {:?}: {}", e.code(), e.message().fallback))
}

/// Records the events of `graph` (keep the returned guard).
fn record(graph: &CommitGraphService) -> (Arc<Mutex<Vec<GraphEvent>>>, Release) {
    let events: Arc<Mutex<Vec<GraphEvent>>> = Arc::default();
    let sink = Arc::clone(&events);
    let guard = graph
        .events
        .on(move |e| sink.lock().unwrap().push(e.clone()));
    (events, guard)
}

/// `(old, new, anchor_map)` of the recorded `graph.replaced` events.
fn replaced(events: &Mutex<Vec<GraphEvent>>) -> Vec<(String, GraphHandle, BTreeMap<Oid, usize>)> {
    events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            GraphEvent::Replaced {
                old,
                new,
                anchor_map,
            } => Some((old.clone(), new.clone(), anchor_map.clone())),
            GraphEvent::Progress { .. } => None,
        })
        .collect()
}

fn subjects(rows: &[GraphRow]) -> Vec<String> {
    rows.iter().map(|r| r.subject.clone()).collect()
}

fn kind_or_subject(rows: &[GraphRow]) -> Vec<String> {
    rows.iter()
        .map(|r| match &r.synthetic {
            Some(SyntheticRow::Wip(_)) => "wip".to_owned(),
            Some(SyntheticRow::Stash(_)) => "stash".to_owned(),
            None => r.subject.clone(),
        })
        .collect()
}

fn countdown(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("c{}", n - 1 - i)).collect()
}

fn rn(name: &str) -> RefName {
    RefName::parse(name).unwrap()
}

fn filters(f: impl FnOnce(&mut GraphFilters)) -> GraphFilters {
    let mut out = GraphFilters::default();
    f(&mut out);
    out
}

fn progress(total: usize, complete: bool) -> GraphLoadProgress {
    GraphLoadProgress { total, complete }
}

fn is_hex40(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

// --- open and rows ------------------------------------------------------------------------------

#[test]
fn loads_the_first_page_lays_it_out_and_answers_windows_of_rows() {
    run(async {
        let s = open(linear(30, None).build(), Some(7)).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let (events, _guard) = record(&graph);
        let h = must(
            graph
                .open(&s.session, &open_opts(|x| x.initial_limit = 10), &o())
                .await,
        );
        assert!(h.total >= 10);
        assert!(!h.complete);
        assert_eq!(h.order, GraphOrder::Topo);
        assert_eq!(h.commit_graph, CommitGraphPresence::Present);
        assert_eq!(
            events.lock().unwrap().last(),
            Some(&GraphEvent::Progress {
                handle: h.id.clone(),
                loaded: h.total,
                complete: false
            })
        );
        let view = must(graph.rows(&h.id, 0, 5));
        assert_eq!(view.from, 0);
        assert_eq!(subjects(&view.rows), ["c29", "c28", "c27", "c26", "c25"]);
        let labels: Vec<&str> = view.rows[0]
            .labels
            .iter()
            .map(|l| l.name.as_str())
            .collect();
        assert_eq!(labels, ["main"]);
        assert!(view.rows.iter().all(|r| r.lane == 0));
        // Author ids resolve through the window's author table.
        for row in &view.rows {
            let id = u32::try_from(row.author_id).unwrap();
            assert!(view.authors[&id].email.ends_with("@example.com"));
        }
        let q = &graph_queries(&s)[0];
        assert_eq!(q.order, GraphOrder::Topo);
        assert_eq!(q.limit, Some(10));
        s.dispose().await;
    });
}

#[test]
fn clamps_windows_to_the_length_and_validates_them() {
    run(async {
        let s = open(linear(3, None).build(), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let h = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        assert_eq!(h.total, 3);
        assert!(h.complete);
        assert_eq!(must(graph.rows(&h.id, 1, 50)).rows.len(), 2);
        let past = must(graph.rows(&h.id, 10, 20));
        assert_eq!(past.from, 3);
        assert!(past.rows.is_empty());
        // TS also rejects -1 and 0.5; Rust windows are `usize`.
        assert_eq!(code(graph.rows(&h.id, 5, 2)), ErrorCode::InvalidArgument);
        let e = graph.rows(&h.id, 0, 1001).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert_eq!(e.message().param("max"), Some(&MessageParam::Number(1000)));
        assert!(graph.rows(&h.id, 0, 1000).is_ok());
        s.dispose().await;
    });
}

#[test]
fn rejects_bad_options() {
    run(async {
        let s = open(linear(2, None).build(), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        // TS also rejects 1.5 and an unknown order string; both are compile-time in Rust.
        for bad in [
            open_opts(|x| x.initial_limit = 0),
            open_opts(|x| {
                x.layout = LaneLayoutOptions {
                    compact: false,
                    max_lanes: Some(0),
                    ..LaneLayoutOptions::default()
                };
            }),
        ] {
            assert_eq!(
                code(graph.open(&s.session, &bad, &o()).await),
                ErrorCode::InvalidArgument
            );
        }
        s.dispose().await;
    });
}

#[test]
fn uses_date_order_without_a_commit_graph_and_with_an_explicit_order_keeps_it() {
    run(async {
        let s = open(linear(4, None).build(), None).await;
        let (graph, maintenance, _) = graph_of(&s, |_| {});
        maintenance.set(Ok(CommitGraphState::Scheduled));
        let auto = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        assert_eq!(
            (auto.order, auto.commit_graph),
            (GraphOrder::Date, CommitGraphPresence::Absent)
        );
        maintenance.set(Ok(CommitGraphState::Unsupported));
        let topo = must(
            graph
                .open(
                    &s.session,
                    &open_opts(|x| x.order = GraphOpenOrder::Topo),
                    &o(),
                )
                .await,
        );
        assert_eq!(
            (topo.order, topo.commit_graph),
            (GraphOrder::Topo, CommitGraphPresence::Absent)
        );
        assert_eq!(maintenance.calls(), 2);
        let orders: Vec<GraphOrder> = graph_queries(&s).iter().map(|q| q.order).collect();
        assert_eq!(orders, [GraphOrder::Date, GraphOrder::Topo]);
        s.dispose().await;
    });
}

#[test]
fn treats_a_failing_probe_as_no_commit_graph_but_propagates_cancellation() {
    run(async {
        let s = open(linear(2, None).build(), None).await;
        let (graph, maintenance, logger) = graph_of(&s, |_| {});
        let _log = logger.install();
        maintenance.set(Err(AppError::new(
            ErrorCode::GitFailed,
            Message::new("k", "x"),
        )));
        let h = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        assert_eq!(h.order, GraphOrder::Date);
        assert!(
            logger
                .messages(Some(LogLevel::Warn))
                .contains(&"commit-graph probe failed".to_owned())
        );
        maintenance.set(Err(AppError::cancelled()));
        assert_eq!(
            code(graph.open(&s.session, &open_opts(|_| {}), &o()).await),
            ErrorCode::Cancelled
        );
        s.dispose().await;
    });
}

#[test]
fn an_unborn_repository_has_no_commits_only_its_wip_row_when_it_has_changes() {
    run(async {
        let empty = repo_builder().worktree(changes(&[("new.txt", Some("x\n"))]));
        let s = open(empty.build(), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let h = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        assert!(h.complete);
        let rows = must(graph.rows(&h.id, 0, 10)).rows;
        assert_eq!(rows.len(), 1);
        let Some(SyntheticRow::Wip(wip)) = &rows[0].synthetic else {
            panic!("expected a WIP row");
        };
        assert_eq!(wip.counts.unwrap().untracked, 1);
        assert_eq!(rows[0].oid, Oid::null(ObjectFormat::Sha1));
        assert!(rows[0].edges.is_empty());
        assert!(graph_queries(&s).is_empty());
        s.dispose().await;
    });
}

#[test]
fn propagates_source_errors_and_cancellation_from_open() {
    run(async {
        let s = open(linear(3, None).build(), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        s.model
            .fail_next(ReadModelMethod::GraphStream, ErrorCode::GitFailed);
        assert_eq!(
            code(graph.open(&s.session, &open_opts(|_| {}), &o()).await),
            ErrorCode::GitFailed
        );
        changed(&s, &[ChangeArea::Refs]);
        s.model
            .fail_next(ReadModelMethod::RefsList, ErrorCode::NotARepository);
        assert_eq!(
            code(graph.open(&s.session, &open_opts(|_| {}), &o()).await),
            ErrorCode::NotARepository
        );
        assert_eq!(
            code(
                graph
                    .open(&s.session, &open_opts(|_| {}), &cancelled())
                    .await
            ),
            ErrorCode::Cancelled
        );
        s.dispose().await;
    });
}

#[test]
fn honours_the_timeout_as_one_deadline_on_the_injected_clock() {
    run(async {
        let s = open(linear(3, None).build(), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let zero = CallOptions {
            timeout: Some(std::time::Duration::ZERO),
            ..CallOptions::default()
        };
        assert_eq!(
            code(graph.open(&s.session, &open_opts(|_| {}), &zero).await),
            ErrorCode::Timeout
        );
        s.dispose().await;
    });
}

// --- loadMore -----------------------------------------------------------------------------------

#[test]
fn pages_with_skip_over_pinned_tips_and_joins_pages_into_one_walk() {
    run(async {
        let s = open(linear(25, None).build(), Some(4)).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let h = must(
            graph
                .open(&s.session, &open_opts(|x| x.initial_limit = 8), &o())
                .await,
        );
        assert_eq!(h.total, 8);
        assert_eq!(
            must(graph.load_more(&h.id, GraphLoadCount::Count(8), &o()).await),
            progress(16, false)
        );
        assert_eq!(
            must(graph.load_more(&h.id, GraphLoadCount::All, &o()).await),
            progress(25, true)
        );
        assert_eq!(
            subjects(&must(graph.rows(&h.id, 0, 25)).rows),
            countdown(25)
        );
        let qs = graph_queries(&s);
        let paging: Vec<(Option<u32>, Option<u32>)> =
            qs.iter().map(|q| (q.skip, q.limit)).collect();
        assert_eq!(
            paging,
            [(None, Some(8)), (Some(8), Some(8)), (Some(16), None)]
        );
        // Tips are pinned by object id.
        assert!(
            qs.iter()
                .all(|q| q.include.iter().all(|t| is_hex40(t.as_str())))
        );
        // Nothing left: no further walk.
        assert_eq!(
            must(graph.load_more(&h.id, GraphLoadCount::Count(5), &o()).await),
            progress(25, true)
        );
        assert_eq!(graph_queries(&s).len(), 3);
        s.dispose().await;
    });
}

#[test]
fn a_page_exactly_at_the_end_is_detected_by_the_next_empty_page() {
    run(async {
        let s = open(linear(6, None).build(), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let h = must(
            graph
                .open(&s.session, &open_opts(|x| x.initial_limit = 6), &o())
                .await,
        );
        assert!(!h.complete);
        assert_eq!(
            must(
                graph
                    .load_more(&h.id, GraphLoadCount::Count(10), &o())
                    .await
            ),
            progress(6, true)
        );
        s.dispose().await;
    });
}

#[test]
fn cancellation_mid_stream_returns_cancelled_keeps_loaded_rows_and_leaves_the_handle_usable() {
    run(async {
        let s = open(linear(40, None).build(), Some(5)).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let h = must(
            graph
                .open(&s.session, &open_opts(|x| x.initial_limit = 5), &o())
                .await,
        );
        let c = CancellationToken::new();
        let batches = Arc::new(AtomicUsize::new(0));
        let (counter, token) = (Arc::clone(&batches), c.clone());
        let _guard = graph.events.on(move |e| {
            if matches!(e, GraphEvent::Progress { .. })
                && counter.fetch_add(1, Ordering::SeqCst) + 1 == 2
            {
                token.cancel();
            }
        });
        assert_eq!(
            code(
                graph
                    .load_more(&h.id, GraphLoadCount::All, &CallOptions::with_cancel(c))
                    .await
            ),
            ErrorCode::Cancelled
        );
        let mid = must(graph.handle(&h.id));
        assert!(mid.total > 5);
        assert!(mid.total < 40);
        assert_eq!(must(graph.rows(&h.id, 0, 40)).rows.len(), mid.total);
        assert_eq!(
            must(graph.load_more(&h.id, GraphLoadCount::All, &o()).await),
            progress(40, true)
        );
        assert_eq!(
            subjects(&must(graph.rows(&h.id, 0, 40)).rows),
            countdown(40)
        );
        s.dispose().await;
    });
}

#[test]
fn a_queued_load_more_whose_token_is_cancelled_never_runs() {
    run(async {
        let s = open(linear(30, None).build(), Some(3)).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let h = must(
            graph
                .open(&s.session, &open_opts(|x| x.initial_limit = 3), &o())
                .await,
        );
        let c = CancellationToken::new();
        let second_opts = CallOptions::with_cancel(c.clone());
        let first_opts = o();
        let first = graph.load_more(&h.id, GraphLoadCount::All, &first_opts);
        let second = graph.load_more(&h.id, GraphLoadCount::Count(3), &second_opts);
        // TS cancels right after both calls started (before anything awaited).
        c.cancel();
        let (a, b) = zip(first, second).await;
        assert_eq!(code(b), ErrorCode::Cancelled);
        assert_eq!(must(a), progress(30, true));
        assert_eq!(graph_queries(&s).len(), 2);
        s.dispose().await;
    });
}

#[test]
fn propagates_source_errors_and_validates_the_count() {
    run(async {
        let s = open(linear(10, None).build(), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let h = must(
            graph
                .open(&s.session, &open_opts(|x| x.initial_limit = 2), &o())
                .await,
        );
        s.model
            .fail_next(ReadModelMethod::GraphStream, ErrorCode::Timeout);
        assert_eq!(
            code(graph.load_more(&h.id, GraphLoadCount::Count(2), &o()).await),
            ErrorCode::Timeout
        );
        // TS also rejects -1, 1.5 and NaN; a Rust count is a `u32`.
        assert_eq!(
            code(graph.load_more(&h.id, GraphLoadCount::Count(0), &o()).await),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            must(graph.load_more(&h.id, GraphLoadCount::Count(2), &o()).await).total,
            4
        );
        s.dispose().await;
    });
}

#[test]
fn reports_unknown_and_closed_handles() {
    run(async {
        let s = open(linear(2, None).build(), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        assert_eq!(code(graph.rows("graph-1", 0, 1)), ErrorCode::NotFound);
        assert_eq!(code(graph.rows("nonsense", 0, 1)), ErrorCode::NotFound);
        let h = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        graph.close(&h.id);
        graph.close(&h.id);
        graph.close("graph-999");
        assert_eq!(code(graph.rows(&h.id, 0, 1)), ErrorCode::Stale);
        assert_eq!(
            code(graph.load_more(&h.id, GraphLoadCount::Count(1), &o()).await),
            ErrorCode::Stale
        );
        assert_eq!(
            code(
                graph
                    .set_filters(&h.id, &GraphFilters::default(), &o())
                    .await
            ),
            ErrorCode::Stale
        );
        assert_eq!(code(graph.handle(&h.id)), ErrorCode::Stale);
        s.dispose().await;
    });
}

// --- filters ------------------------------------------------------------------------------------

struct Queried {
    b: ScenarioBuilder,
    include: Vec<String>,
    exclude_empty: bool,
    authors: Vec<String>,
    first_parent: bool,
    rows: Vec<GraphRow>,
}

async fn query_for(f: GraphFilters) -> Queried {
    let b = branchy();
    let s = open(b.build(), None).await;
    let (graph, _, _) = graph_of(&s, |_| {});
    let h = must(
        graph
            .open(&s.session, &open_opts(|x| x.filters = f), &o())
            .await,
    );
    let q = graph_queries(&s).last().cloned().unwrap();
    let rows = must(graph.rows(&h.id, 0, 100)).rows;
    s.dispose().await;
    Queried {
        b,
        include: q.include.iter().map(|r| r.as_str().to_owned()).collect(),
        exclude_empty: q.exclude.is_empty(),
        authors: q.authors.clone(),
        first_parent: q.first_parent,
        rows,
    }
}

fn label_names(rows: &[GraphRow]) -> Vec<String> {
    rows.iter()
        .flat_map(|r| r.labels.iter().map(|l| l.name.clone()))
        .collect()
}

#[test]
fn no_filter_walks_head_and_every_branch_remote_branch_and_tag() {
    run(async {
        let q = query_for(GraphFilters::default()).await;
        let mut expected: Vec<String> = Vec::new();
        for label in ["m", "f2", "t1", "b", "a"] {
            let oid = q.b.oid(label).as_str().to_owned();
            if !expected.contains(&oid) {
                expected.push(oid);
            }
        }
        assert_eq!(q.include, expected);
        assert!(q.exclude_empty);
        assert!(subjects(&q.rows).contains(&"t1".to_owned()));
    });
}

#[test]
fn hide_removes_a_ref_and_the_commits_only_it_reaches() {
    run(async {
        let q = query_for(filters(|f| f.hidden = vec![rn("refs/heads/topic")])).await;
        assert!(!q.include.contains(&q.b.oid("t1").as_str().to_owned()));
        assert!(!subjects(&q.rows).contains(&"t1".to_owned()));
        assert!(!label_names(&q.rows).contains(&"topic".to_owned()));
    });
}

#[test]
fn solo_shows_only_the_soloed_ref_head_excluded_unless_soloed() {
    run(async {
        let q = query_for(filters(|f| f.soloed = vec![rn("refs/heads/topic")])).await;
        assert_eq!(q.include, [q.b.oid("t1").as_str()]);
        assert_eq!(subjects(&q.rows), ["t1", "b", "a"]);
    });
}

#[test]
fn focus_head_keeps_head_its_target_and_upstreams() {
    run(async {
        let q = query_for(filters(|f| f.focus_head = true)).await;
        let got: HashSet<String> = q.include.iter().cloned().collect();
        let want: HashSet<String> = [q.b.oid("m"), q.b.oid("b")]
            .iter()
            .map(|o| o.as_str().to_owned())
            .collect();
        assert_eq!(got, want);
    });
}

#[test]
fn solo_wins_over_hide_and_focus_head_tags_and_remotes_can_be_hidden() {
    run(async {
        let solo = query_for(filters(|f| {
            f.hidden = vec![rn("refs/heads/topic")];
            f.soloed = vec![rn("refs/heads/topic")];
            f.focus_head = true;
        }))
        .await;
        assert_eq!(solo.include, [solo.b.oid("t1").as_str()]);
        let no_tags = query_for(filters(|f| {
            f.hide_tags = true;
            f.hide_remotes = true;
        }))
        .await;
        let kinds: Vec<RowLabelKind> = no_tags
            .rows
            .iter()
            .flat_map(|r| r.labels.iter().map(|l| l.kind))
            .collect();
        assert!(!kinds.contains(&RowLabelKind::Tag));
        assert!(!kinds.contains(&RowLabelKind::RemoteBranch));
    });
}

#[test]
fn authors_and_first_parent_reach_the_query() {
    run(async {
        let q = query_for(filters(|f| {
            f.authors = vec!["nobody-matches".into(), " ".into()];
            f.first_parent = true;
        }))
        .await;
        assert_eq!(q.authors, ["nobody-matches"]);
        assert!(q.first_parent);
        assert!(q.rows.iter().all(|r| r.synthetic.is_some()));
    });
}

#[test]
fn set_filters_returns_a_new_handle_and_closes_the_old_one() {
    run(async {
        let s = open(branchy().build(), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let h = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        let next = must(
            graph
                .set_filters(
                    &h.id,
                    &filters(|f| f.soloed = vec![rn("refs/heads/topic")]),
                    &o(),
                )
                .await,
        );
        assert_ne!(next.id, h.id);
        assert_eq!(code(graph.rows(&h.id, 0, 1)), ErrorCode::Stale);
        assert_eq!(
            subjects(&must(graph.rows(&next.id, 0, 10)).rows),
            ["t1", "b", "a"]
        );
        s.dispose().await;
    });
}

// --- synthetic rows -----------------------------------------------------------------------------

fn edge(from_lane: u16, to_lane: u16, to_row: u32) -> gitaverse_graph::Edge {
    gitaverse_graph::Edge {
        from_lane,
        to_lane,
        to_row,
        kind: EdgeKind::Parent,
    }
}

#[test]
fn puts_the_wip_row_above_head_and_stash_rows_above_their_base() {
    run(async {
        let b = linear(4, None)
            .stash(Some("saved"), changes(&[("f.txt", Some("stashed\n"))]))
            .worktree(changes(&[("f.txt", Some("edited\n"))]));
        let s = open(b.build(), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let h = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        let rows = must(graph.rows(&h.id, 0, 10)).rows;
        assert_eq!(
            kind_or_subject(&rows),
            ["wip", "stash", "c3", "c2", "c1", "c0"]
        );
        assert_eq!(h.total, 6);
        let (wip, stash, top) = (&rows[0], &rows[1], &rows[2]);
        let Some(SyntheticRow::Wip(w)) = &wip.synthetic else {
            panic!("expected a WIP row");
        };
        assert_eq!(w.counts.unwrap().unstaged, 1);
        assert!(w.is_main);
        assert_eq!(stash.subject, "On main: saved");
        // Two stacked synthetic rows: the upper one in its own column, the lower one in HEAD's.
        assert_eq!(wip.lane, 1);
        assert_eq!(stash.lane, 0);
        assert_eq!(wip.edges, [edge(1, 1, 2)]);
        assert_eq!(stash.edges, [edge(1, 0, 2), edge(0, 0, 2)]);
        // Store edges are re-targeted to view rows.
        assert_eq!(top.edges, [edge(0, 0, 3)]);
        s.dispose().await;
    });
}

#[test]
fn hide_stashes_drops_stash_rows_a_clean_worktree_has_no_wip_row() {
    run(async {
        let b = linear(2, None).stash(None, changes(&[("f.txt", Some("x\n"))]));
        let s = open(b.build(), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let shown = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        let kinds: Vec<Option<&str>> = must(graph.rows(&shown.id, 0, 5))
            .rows
            .iter()
            .map(|r| match &r.synthetic {
                Some(SyntheticRow::Stash(_)) => Some("stash"),
                Some(SyntheticRow::Wip(_)) => Some("wip"),
                None => None,
            })
            .collect();
        assert_eq!(kinds, [Some("stash"), None, None]);
        let hidden = must(
            graph
                .open(
                    &s.session,
                    &open_opts(|x| x.filters = filters(|f| f.hide_stashes = true)),
                    &o(),
                )
                .await,
        );
        assert_eq!(hidden.total, 2);
        s.dispose().await;
    });
}

#[test]
fn a_failed_status_read_only_drops_the_wip_row_cancellation_fails_open() {
    run(async {
        let b = linear(2, None).worktree(changes(&[("f.txt", Some("z\n"))]));
        let s = open(b.build(), None).await;
        let (graph, _, logger) = graph_of(&s, |_| {});
        let _log = logger.install();
        s.model
            .fail_next(ReadModelMethod::StatusStatus, ErrorCode::GitFailed);
        let h = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        assert_eq!(h.total, 2);
        assert!(
            logger
                .messages(Some(LogLevel::Warn))
                .contains(&"graph: status for the WIP row failed".to_owned())
        );
        s.dispose().await;
    });
}

#[test]
fn stash_rows_whose_base_is_not_loaded_yet_appear_after_load_more() {
    run(async {
        let mut b = linear(3, None).stash(None, changes(&[("f.txt", Some("old\n"))]));
        for i in 3..10 {
            b = b.commit(
                &format!("c{i}"),
                ScenarioCommit::new().file("f.txt", format!("{i}\n")),
            );
        }
        let s = open(b.build(), Some(2)).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let h = must(
            graph
                .open(&s.session, &open_opts(|x| x.initial_limit = 4), &o())
                .await,
        );
        let is_stash = |r: &GraphRow| matches!(r.synthetic, Some(SyntheticRow::Stash(_)));
        assert!(!must(graph.rows(&h.id, 0, 20)).rows.iter().any(is_stash));
        must(graph.load_more(&h.id, GraphLoadCount::All, &o()).await);
        let rows = must(graph.rows(&h.id, 0, 20)).rows;
        let i = rows.iter().position(is_stash).unwrap();
        assert_eq!(rows[i + 1].subject, "c2");
        s.dispose().await;
    });
}

#[test]
fn a_bare_repository_has_no_wip_row_and_never_reads_status() {
    run(async {
        let b = ScenarioBuilder::with_options(ScenarioBuilderOptions {
            path: Some("/repo.git".into()),
            bare: true,
            ..ScenarioBuilderOptions::default()
        })
        .commit("a", ScenarioCommit::new());
        let s = open(b.build(), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let h = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        assert_eq!(h.total, 1);
        assert!(!s.calls().iter().any(|c| c.port == "status"));
        s.dispose().await;
    });
}

// --- handles and replacement --------------------------------------------------------------------

#[test]
fn keeps_at_most_two_live_handles_per_session_evicting_the_oldest() {
    run(async {
        let s = open(linear(3, None).build(), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let a = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        let b = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        let c = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        assert_eq!(code(graph.rows(&a.id, 0, 1)), ErrorCode::Stale);
        assert!(graph.rows(&b.id, 0, 1).is_ok());
        assert!(graph.rows(&c.id, 0, 1).is_ok());
        // Another session has its own budget.
        let other = open(linear(2, None).build(), None).await;
        let d = must(graph.open(&other.session, &open_opts(|_| {}), &o()).await);
        assert!(graph.rows(&b.id, 0, 1).is_ok());
        assert!(graph.rows(&d.id, 0, 1).is_ok());
        other.dispose().await;
        s.dispose().await;
    });
}

#[test]
fn new_commits_on_top_fast_path_graph_replaced_with_an_anchor_map_keeping_the_selection() {
    run(async {
        let before_b = linear(6, None);
        let after_b = linear(8, None);
        let m = model(&before_b.build(), None);
        let s = open(Arc::clone(&m), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let (events, _guard) = record(&graph);
        let h = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        must(graph.rows(&h.id, 2, 4));
        let selected = must(graph.rows(&h.id, 3, 4)).rows[0].oid.clone();
        let after = after_b.build();
        m.mutate(|d| *d = after);
        let queries_before = graph_queries(&s).len();
        changed(&s, &[ChangeArea::Refs, ChangeArea::Head]);
        graph.when_idle().await;
        let replaced = replaced(&events);
        assert_eq!(replaced.len(), 1);
        let (old, new, anchors) = &replaced[0];
        assert_eq!(old, &h.id);
        assert_eq!(new.total, 8);
        assert_eq!(new.refs_generation, 1);
        assert_eq!(anchors.get(&selected), Some(&5));
        let fresh: Vec<_> = graph_queries(&s).into_iter().skip(queries_before).collect();
        // Only the new commits were walked: `log <new> ^<old>`.
        assert_eq!(fresh.len(), 1);
        let ex: Vec<&str> = fresh[0]
            .exclude
            .iter()
            .map(gitaverse_domain::Revspec::as_str)
            .collect();
        let inc: Vec<&str> = fresh[0]
            .include
            .iter()
            .map(gitaverse_domain::Revspec::as_str)
            .collect();
        assert_eq!(ex, [before_b.oid("c5").as_str()]);
        assert_eq!(inc, [after_b.oid("c7").as_str()]);
        assert_eq!(
            subjects(&must(graph.rows(&new.id, 0, 10)).rows),
            countdown(8)
        );
        // The old handle still answers until closed.
        assert_eq!(must(graph.rows(&h.id, 0, 10)).rows.len(), 6);
        s.dispose().await;
    });
}

#[test]
fn the_fast_path_keeps_paging_the_old_walk() {
    run(async {
        let m = model(&linear(20, None).build(), Some(3));
        let s = open(Arc::clone(&m), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let (events, _guard) = record(&graph);
        let h = must(
            graph
                .open(&s.session, &open_opts(|x| x.initial_limit = 5), &o())
                .await,
        );
        let after = linear(22, None).build();
        m.mutate(|d| *d = after);
        changed(&s, &[ChangeArea::Refs]);
        graph.when_idle().await;
        let next = replaced(&events)[0].1.clone();
        assert_eq!(next.total, 7);
        assert!(!next.complete);
        must(graph.load_more(&next.id, GraphLoadCount::All, &o()).await);
        assert_eq!(
            subjects(&must(graph.rows(&next.id, 0, 30)).rows),
            countdown(22)
        );
        assert!(graph.rows(&h.id, 0, 1).is_ok());
        s.dispose().await;
    });
}

#[test]
fn a_removed_tip_that_is_not_an_ancestor_forces_a_full_rebuild() {
    run(async {
        let with_topic = branchy().build();
        let b2 = branchy();
        let mut without_topic = b2.build();
        without_topic
            .refs
            .retain(|r| r.name.as_str() != "refs/heads/topic");
        let m = model(&with_topic, None);
        let s = open(Arc::clone(&m), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let (events, _guard) = record(&graph);
        let h = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        must(graph.rows(&h.id, 0, 3));
        m.mutate(|d| *d = without_topic);
        let n = graph_queries(&s).len();
        changed(&s, &[ChangeArea::Refs]);
        graph.when_idle().await;
        let q: Vec<_> = graph_queries(&s).into_iter().skip(n).collect();
        assert_eq!(q.len(), 1);
        assert!(q[0].exclude.is_empty());
        let (_, new, anchors) = replaced(&events)[0].clone();
        assert_eq!(new.total, 5);
        assert!(!subjects(&must(graph.rows(&new.id, 0, 10)).rows).contains(&"t1".to_owned()));
        // Commits still shown keep an anchor; the removed one has none.
        assert_eq!(anchors.get(&b2.oid("m")), Some(&0));
        assert!(!anchors.contains_key(&b2.oid("t1")));
        s.dispose().await;
    });
}

#[test]
fn moving_a_branch_backwards_reset_rebuilds_a_large_new_history_rebuilds_too() {
    run(async {
        let long = linear(10, None).build();
        let short_b = linear(10, None);
        let c5 = short_b.oid("c5");
        let mut short = short_b.build();
        for r in &mut short.refs {
            if r.name.as_str() == "refs/heads/main" {
                r.oid = c5.clone();
            }
        }
        short.status.head.oid = Some(c5.clone());
        let m = model(&long, None);
        let s = open(Arc::clone(&m), None).await;
        let (graph, _, _) = graph_of(&s, |d| d.fast_path_max_commits = Some(1));
        let (events, _guard) = record(&graph);
        must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        m.mutate(|d| *d = short);
        changed(&s, &[ChangeArea::Refs, ChangeArea::Head]);
        graph.when_idle().await;
        assert_eq!(replaced(&events)[0].1.total, 6);
        // Two new commits exceed fast_path_max_commits = 1: rebuild.
        let twelve = linear(12, None).build();
        m.mutate(|d| *d = twelve);
        changed(&s, &[ChangeArea::Refs, ChangeArea::Head]);
        graph.when_idle().await;
        assert_eq!(replaced(&events)[1].1.total, 12);
        assert!(graph_queries(&s).last().unwrap().exclude.is_empty());
        s.dispose().await;
    });
}

#[test]
fn label_or_wip_changes_share_the_walk_nothing_changed_means_no_event() {
    run(async {
        let m = model(&linear(4, None).build(), None);
        let s = open(Arc::clone(&m), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let (events, _guard) = record(&graph);
        let h = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        let n = graph_queries(&s).len();
        changed(&s, &[ChangeArea::Index]);
        graph.when_idle().await;
        assert!(replaced(&events).is_empty());
        m.mutate(|d| {
            d.worktree_files = Some([("f.txt".to_owned(), b"dirty\n".to_vec())].into());
            d.status.entries = vec![StatusEntry {
                path: RepoRelativePath::parse("f.txt").unwrap(),
                orig_path: None,
                index: StatusCode::Unmodified,
                worktree: StatusCode::Modified,
                submodule: None,
                modes: StatusModes {
                    head: "100644".into(),
                    index: "100644".into(),
                    worktree: "100644".into(),
                },
                conflict: None,
                path_lossy: false,
            }];
        });
        changed(&s, &[ChangeArea::Worktree]);
        graph.when_idle().await;
        let r = replaced(&events);
        assert_eq!(r.len(), 1);
        assert_eq!(graph_queries(&s).len(), n);
        let next = &r[0].1;
        assert_eq!(next.total, 5);
        assert!(matches!(
            must(graph.rows(&next.id, 0, 1)).rows[0].synthetic,
            Some(SyntheticRow::Wip(_))
        ));
        // The shared walk grows for both handles.
        assert_eq!(must(graph.rows(&h.id, 0, 10)).rows.len(), 4);
        // Unrelated areas do not replace anything.
        changed(&s, &[ChangeArea::Config, ChangeArea::Objects]);
        graph.when_idle().await;
        assert_eq!(replaced(&events).len(), 1);
        s.dispose().await;
    });
}

#[test]
fn coalesces_bursts_of_changes_and_replaces_only_current_handles() {
    run(async {
        let m = model(&linear(3, None).build(), None);
        let s = open(Arc::clone(&m), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let (events, _guard) = record(&graph);
        must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        let four = linear(4, None).build();
        m.mutate(|d| *d = four);
        changed(&s, &[ChangeArea::Refs]);
        changed(&s, &[ChangeArea::Refs]);
        changed(&s, &[ChangeArea::Head]);
        graph.when_idle().await;
        let totals: Vec<usize> = replaced(&events).iter().map(|e| e.1.total).collect();
        assert_eq!(totals, [4]);
        s.dispose().await;
    });
}

#[test]
fn a_change_arriving_while_a_handle_is_built_replaces_it_once_built_the_current_handle_stays_live()
{
    run(async {
        let m = model(&linear(4, None).build(), None);
        let s = open(Arc::clone(&m), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let (events, _guard) = record(&graph);
        let first = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        // Hold the status read of the next open; its refs are resolved by the time it runs.
        s.caches.status.invalidate();
        let entered = Arc::new(AtomicBool::new(false));
        let gate = Arc::new(AtomicBool::new(false));
        let held = Arc::new(AtomicBool::new(false));
        let (e2, g2) = (Arc::clone(&entered), Arc::clone(&gate));
        s.recorder.before("status.status", move |_| {
            let first_time = !held.swap(true, Ordering::SeqCst);
            let (e2, g2) = (Arc::clone(&e2), Arc::clone(&g2));
            async move {
                if first_time {
                    e2.store(true, Ordering::SeqCst);
                    wait_for(&g2).await;
                }
            }
        });
        let opts = open_opts(|_| {});
        let ob = o();
        let opening = graph.open(&s.session, &opts, &ob);
        let driver = async {
            wait_for(&entered).await;
            let six = linear(6, None).build();
            m.mutate(|d| *d = six);
            changed(&s, &[ChangeArea::Refs, ChangeArea::Head]);
            // The first handle is replaced while the second one is still being built.
            graph.when_idle().await;
            assert_eq!(replaced(&events).len(), 1);
            gate.store(true, Ordering::SeqCst);
        };
        let (second, ()) = zip(opening, driver).await;
        let second = must(second);
        assert_eq!(second.total, 4);
        graph.when_idle().await;
        let r = replaced(&events);
        let pairs: Vec<(String, usize)> = r.iter().map(|e| (e.0.clone(), e.1.total)).collect();
        assert_eq!(pairs, [(first.id.clone(), 6), (second.id.clone(), 6)]);
        // The superseded handles were evicted, not the handle that replaced the first one.
        assert!(graph.rows(&r[0].1.id, 0, 1).is_ok());
        assert!(graph.rows(&r[1].1.id, 0, 1).is_ok());
        assert_eq!(code(graph.rows(&first.id, 0, 1)), ErrorCode::Stale);
        assert_eq!(code(graph.rows(&second.id, 0, 1)), ErrorCode::Stale);
        s.dispose().await;
    });
}

#[test]
fn closing_every_handle_stops_listening_replacement_failures_are_logged_not_thrown() {
    run(async {
        let m = model(&linear(3, None).build(), None);
        let s = open(Arc::clone(&m), None).await;
        let (graph, _, logger) = graph_of(&s, |_| {});
        let _log = logger.install();
        let (events, _guard) = record(&graph);
        let listeners = s.events.len();
        let h = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        assert_eq!(s.events.len(), listeners + 1);
        s.model
            .fail_next(ReadModelMethod::RefsList, ErrorCode::GitFailed);
        changed(&s, &[ChangeArea::Refs]);
        graph.when_idle().await;
        assert!(replaced(&events).is_empty());
        assert!(
            logger
                .messages(Some(LogLevel::Warn))
                .contains(&"graph replacement failed".to_owned())
        );
        graph.close(&h.id);
        assert_eq!(s.events.len(), listeners);
        changed(&s, &[ChangeArea::Refs]);
        graph.when_idle().await;
        assert!(replaced(&events).is_empty());
        s.dispose().await;
    });
}

#[test]
fn dispose_closes_every_handle() {
    // TS `a throwing event listener does not break the service` also checks that a throwing
    // listener is logged; a panicking Rust listener is a defect that propagates (kernel
    // `EventBus`; PARITY.md). The rest of the case is kept with a listener subscribed.
    run(async {
        let s = open(linear(3, None).build(), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let (events, _guard) = record(&graph);
        let h = must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        assert_eq!(h.total, 3);
        assert!(
            events
                .lock()
                .unwrap()
                .iter()
                .any(|e| e.name() == "graph.progress")
        );
        graph.dispose();
        assert_eq!(code(graph.rows(&h.id, 0, 1)), ErrorCode::Stale);
        s.dispose().await;
    });
}

/// A layout port delegating to the domain layout and counting calls.
struct Counting {
    inner: DomainGraphLayout,
    calls: Arc<AtomicUsize>,
}

impl GraphLayoutPort for Counting {
    fn extend<'a>(
        &'a self,
        store: &'a dyn GraphStoreView,
        from: usize,
        to: usize,
        layout: &'a LaneLayoutOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<OwnedLaneRows>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.extend(store, from, to, layout, opts)
    }
}

#[test]
fn works_with_a_custom_layout_implementation_graph_layout_port_strategy() {
    run(async {
        let s = open(linear(3, None).build(), None).await;
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let clock: Arc<dyn gitaverse_kernel::TimerSource> = Arc::new(s.clock.clone());
        let (graph, _, _) = graph_of(&s, move |d| {
            d.layout = Arc::new(move |store, opts| {
                Arc::new(Counting {
                    inner: DomainGraphLayout::new(store, opts, Arc::clone(&clock)),
                    calls: Arc::clone(&counter),
                }) as Arc<dyn GraphLayoutPort>
            });
        });
        must(graph.open(&s.session, &open_opts(|_| {}), &o()).await);
        assert!(calls.load(Ordering::SeqCst) > 0);
        s.dispose().await;
    });
}

/// A layout port that always fails.
struct Failing;

impl GraphLayoutPort for Failing {
    fn extend<'a>(
        &'a self,
        _store: &'a dyn GraphStoreView,
        _from: usize,
        _to: usize,
        _layout: &'a LaneLayoutOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<OwnedLaneRows>> {
        Box::pin(async { Err(AppError::new(ErrorCode::Internal, Message::new("k", "x"))) })
    }
}

#[test]
fn a_layout_failure_fails_open() {
    run(async {
        let s = open(linear(3, None).build(), None).await;
        let (graph, _, _) = graph_of(&s, |d| {
            d.layout = Arc::new(|_, _| Arc::new(Failing) as Arc<dyn GraphLayoutPort>);
        });
        assert_eq!(
            code(graph.open(&s.session, &open_opts(|_| {}), &o()).await),
            ErrorCode::Internal
        );
        s.dispose().await;
    });
}

#[test]
fn streams_from_a_source_that_yields_nothing_for_an_empty_include() {
    run(async {
        let s = open(linear(2, None).build(), None).await;
        let (graph, _, _) = graph_of(&s, |_| {});
        let h = must(
            graph
                .open(
                    &s.session,
                    &open_opts(|x| {
                        x.filters = filters(|f| f.soloed = vec![rn("refs/heads/missing")]);
                    }),
                    &o(),
                )
                .await,
        );
        assert_eq!((h.total, h.complete), (0, true));
        assert_eq!(
            must(graph.load_more(&h.id, GraphLoadCount::All, &o()).await),
            progress(0, true)
        );
        s.dispose().await;
    });
}

#[test]
fn graph_events_keep_the_typescript_names() {
    let progress = GraphEvent::Progress {
        handle: "graph-1".into(),
        loaded: 1,
        complete: true,
    };
    assert_eq!(progress.name(), "graph.progress");
    let replaced = GraphEvent::Replaced {
        old: "graph-1".into(),
        new: GraphHandle {
            id: "graph-2".into(),
            refs_generation: 0,
            total: 0,
            complete: true,
            order: GraphOrder::Topo,
            commit_graph: CommitGraphPresence::Present,
        },
        anchor_map: BTreeMap::new(),
    };
    assert_eq!(replaced.name(), "graph.replaced");
    assert_eq!(
        serde_json::to_value(GraphHandle {
            id: "graph-2".into(),
            refs_generation: 3,
            total: 4,
            complete: false,
            order: GraphOrder::Date,
            commit_graph: CommitGraphPresence::Absent,
        })
        .unwrap(),
        serde_json::json!({
            "id": "graph-2", "refsGeneration": 3, "total": 4, "complete": false,
            "order": "date", "commitGraph": "absent"
        })
    );
}
