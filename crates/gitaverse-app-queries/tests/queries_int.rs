//! Port of `queries/queries.int.test.ts`: the query services on real repositories (git-fixtures)
//! through the real git CLI engine (`gitaverse_application_testing::queries::real_session`, the
//! port of `__fixtures__/real-repo.ts`), commit-graph maintenance included.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::assert_is_empty,
    reason = "real-git integration tests: assertions, fixture repositories on disk"
)]

mod support;

use std::sync::{Arc, Mutex};

use gitaverse_app_queries::{
    BlobReadRequest, CombinedSummaryOptions, CommitGraphProbe, CommitGraphService,
    CommitGraphServiceDeps, CommitSearchService, DiffService, DomainGraphLayout,
    FileDiffRequestOptions, FileHistoryService, GraphEvent, GraphOpenOrder, RefsService,
    StatusService,
};
use gitaverse_app_session::CommitGraphMaintenance;
use gitaverse_application_testing::queries::{RealQuerySession, changed, open_opts, real_session};
use gitaverse_domain::{
    ChangeArea, DiffLineKind, EolStyle, FileHistoryStatus, Oid, RepoRelativePath, Revspec,
    StatusCode, TextEncodingName, WorkingTreeStatus, encode_text,
};
use gitaverse_git_fixtures::{CommitOptions, Repo, RepoFixture, ScenarioName, with_external_git};
use gitaverse_graph::ref_target;
use gitaverse_kernel::{Result, TimerSource};
use gitaverse_ports::{CommitQuery, DiffSpec, GraphOrder, Pickaxe};
use gitaverse_test_support::git_env::IsolatedGitEnv;
use support::{o, run};

fn must<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| panic!("unexpected {:?}: {}", e.code(), e.message().fallback))
}

struct Services {
    refs: Arc<RefsService>,
    status: Arc<StatusService>,
    graph: CommitGraphService,
    maintenance: Arc<CommitGraphMaintenance>,
}

fn services(s: &RealQuerySession) -> Services {
    let refs = Arc::new(RefsService::default());
    let status = Arc::new(StatusService::default());
    let maintenance = Arc::new(CommitGraphMaintenance::new());
    let clock: Arc<dyn TimerSource> = Arc::new(s.clock.clone());
    let mut deps = CommitGraphServiceDeps::new(
        DomainGraphLayout::factory(Arc::clone(&clock)),
        Arc::clone(&maintenance) as Arc<dyn CommitGraphProbe>,
        clock,
    );
    deps.refs = Some(Arc::clone(&refs));
    deps.status = Some(Arc::clone(&status));
    Services {
        refs,
        status,
        graph: CommitGraphService::new(deps),
        maintenance,
    }
}

fn topo() -> gitaverse_app_queries::GraphOpenOptions {
    open_opts(|x| x.order = GraphOpenOrder::Topo)
}

fn oid(repo: &Repo, label: &str) -> Oid {
    Oid::parse(repo.oid(label)).unwrap()
}

fn p(x: &str) -> RepoRelativePath {
    RepoRelativePath::parse(x).unwrap()
}

async fn consistent(s: &RealQuerySession, svc: &Services, handle: &str) -> WorkingTreeStatus {
    let view = must(svc.refs.list(s, &o()).await);
    let st = must(svc.status.get(&*s.session, &o()).await);
    let top: Vec<_> = must(svc.graph.rows(handle, 0, 50))
        .rows
        .into_iter()
        .filter(|r| r.synthetic.is_none())
        .collect();
    let main = view
        .local
        .iter()
        .find(|r| r.name.as_str() == "refs/heads/main")
        .expect("main");
    assert_eq!(st.head.oid.as_ref(), Some(ref_target(main)));
    let labelled = top
        .iter()
        .find(|r| r.labels.iter().any(|l| l.name == "main"))
        .expect("a row labelled main");
    assert_eq!(&labelled.oid, ref_target(main));
    for r in view.local.iter().chain(view.tags.iter()) {
        assert!(
            top.iter().any(|row| &row.oid == ref_target(r)),
            "{}",
            r.name
        );
    }
    st
}

#[test]
fn graph_refs_and_status_stay_consistent_after_fixture_edits() {
    run(async {
        let env = IsolatedGitEnv::new();
        let repo = ScenarioName::Basic.build(&env).unwrap();
        let s = real_session(&repo).await;
        let svc = services(&s);
        let h = must(svc.graph.open(&s.session, &topo(), &o()).await);
        let before = consistent(&s, &svc, &h.id).await;
        assert!(before.entries.is_empty());

        repo.write_file("README.md", "edited\n").unwrap();
        repo.write_file("notes/new file é.txt", "new\n").unwrap();
        changed(&s, &[ChangeArea::Worktree]);
        let dirty = must(svc.status.get(&*s.session, &o()).await);
        let entries: Vec<(&str, StatusCode, StatusCode)> = dirty
            .entries
            .iter()
            .map(|e| (e.path.as_str(), e.index, e.worktree))
            .collect();
        assert_eq!(
            entries,
            [
                ("README.md", StatusCode::Unmodified, StatusCode::Modified),
                (
                    "notes/new file é.txt",
                    StatusCode::Untracked,
                    StatusCode::Untracked
                ),
            ]
        );

        with_external_git(&repo, |git| {
            git(&["add", "-A"])?;
            git(&["commit", "-m", "edit"])
        })
        .unwrap();
        changed(
            &s,
            &[
                ChangeArea::Refs,
                ChangeArea::Head,
                ChangeArea::Index,
                ChangeArea::Worktree,
            ],
        );
        svc.graph.when_idle().await;
        let reopened = must(svc.graph.open(&s.session, &topo(), &o()).await);
        let after = consistent(&s, &svc, &reopened.id).await;
        assert!(after.entries.is_empty());
        assert_eq!(
            must(svc.graph.rows(&reopened.id, 0, 1)).rows[0].subject,
            "edit"
        );
        svc.graph.dispose();
        svc.maintenance.when_idle().await;
        s.dispose().await;
    });
}

#[test]
fn a_commit_made_by_another_tool_yields_graph_replaced_whose_anchor_map_keeps_the_selection() {
    run(async {
        let env = IsolatedGitEnv::new();
        let repo = ScenarioName::Basic.build(&env).unwrap();
        let s = real_session(&repo).await;
        let svc = services(&s);
        let replaced: Arc<Mutex<Vec<GraphEvent>>> = Arc::default();
        let sink = Arc::clone(&replaced);
        let _guard = svc.graph.events.on(move |e| {
            if matches!(e, GraphEvent::Replaced { .. }) {
                sink.lock().unwrap().push(e.clone());
            }
        });
        let h = must(svc.graph.open(&s.session, &topo(), &o()).await);
        let window = must(svc.graph.rows(&h.id, 0, 10)).rows;
        let selected_row = 1;
        let selected = window[selected_row].oid.clone();
        with_external_git(&repo, |git| {
            git(&["commit", "--allow-empty", "-m", "from the terminal"])
        })
        .unwrap();
        changed(&s, &[ChangeArea::Refs, ChangeArea::Head]);
        svc.graph.when_idle().await;
        let events = replaced.lock().unwrap().clone();
        assert_eq!(events.len(), 1);
        let GraphEvent::Replaced {
            old,
            new,
            anchor_map,
        } = &events[0]
        else {
            panic!("expected graph.replaced");
        };
        assert_eq!(old, &h.id);
        let row = anchor_map.get(&selected).copied();
        assert_eq!(row, Some(selected_row + 1));
        let rows = must(svc.graph.rows(&new.id, 0, 10)).rows;
        assert_eq!(rows[0].subject, "from the terminal");
        assert_eq!(rows[row.unwrap()].oid, selected);
        assert_eq!(new.total, h.total + 1);
        svc.graph.dispose();
        svc.maintenance.when_idle().await;
        s.dispose().await;
    });
}

#[test]
fn without_a_commit_graph_the_graph_opens_in_date_order_and_schedules_one_then_topo() {
    run(async {
        let env = IsolatedGitEnv::new();
        let repo = ScenarioName::Basic.build(&env).unwrap();
        let s = real_session(&repo).await;
        let svc = services(&s);
        let auto = open_opts(|x| x.order = GraphOpenOrder::Auto);
        let first = must(svc.graph.open(&s.session, &auto, &o()).await);
        assert_eq!(first.order, GraphOrder::Date);
        assert_eq!(
            first.commit_graph,
            gitaverse_app_queries::CommitGraphPresence::Absent
        );
        svc.maintenance.when_idle().await;
        assert!(s.write_starts().contains(&vec![ChangeArea::Objects]));
        let second = must(svc.graph.open(&s.session, &auto, &o()).await);
        assert_eq!(second.order, GraphOrder::Topo);
        assert_eq!(
            second.commit_graph,
            gitaverse_app_queries::CommitGraphPresence::Present
        );
        svc.graph.dispose();
        s.dispose().await;
    });
}

#[test]
fn combined_summary_with_include_wip_unions_selected_commits_and_uncommitted_changes() {
    run(async {
        let env = IsolatedGitEnv::new();
        let repo = RepoFixture::in_env(&env)
            .commit(
                "a",
                CommitOptions::with_files([("a.txt", "a\n"), ("d.txt", "d\n")]),
            )
            .commit("b", CommitOptions::with_files([("b.txt", "b\n")]))
            .commit(
                "c",
                CommitOptions::with_files([("c.txt", "c\n"), ("a.txt", "a2\n")]),
            )
            .build()
            .unwrap();
        repo.write_file("wip file.txt", "wip\n").unwrap();
        repo.write_file("d.txt", "d changed\n").unwrap();
        repo.write_file("b.txt", "b changed\r\n").unwrap();
        let s = real_session(&repo).await;
        let diffs = DiffService::default();
        let oids = [oid(&repo, "b"), oid(&repo, "c")];
        let files = |d: gitaverse_domain::Diff| -> Vec<(String, char)> {
            d.files
                .iter()
                .map(|f| (f.path.as_str().to_owned(), f.status.as_char()))
                .collect()
        };
        let own = |v: &[(&str, char)]| -> Vec<(String, char)> {
            v.iter().map(|(p, c)| ((*p).to_owned(), *c)).collect()
        };
        let commits = must(
            diffs
                .combined_summary(&s, &oids, &CombinedSummaryOptions::default(), &o())
                .await,
        );
        assert_eq!(
            files(commits),
            own(&[("a.txt", 'M'), ("b.txt", 'A'), ("c.txt", 'A')])
        );
        let with_wip = CombinedSummaryOptions {
            include_wip: true,
            ..CombinedSummaryOptions::default()
        };
        let wip = must(diffs.combined_summary(&s, &oids, &with_wip, &o()).await);
        // The WIP side is the engine's `head` diff (`git diff HEAD`): tracked changes only, so
        // the untracked `wip file.txt` is not listed.
        assert_eq!(
            files(wip),
            own(&[
                ("a.txt", 'M'),
                ("b.txt", 'A'),
                ("c.txt", 'A'),
                ("d.txt", 'M')
            ])
        );
        let file = must(
            diffs
                .file(
                    &s,
                    &DiffSpec::Worktree,
                    &p("b.txt"),
                    &FileDiffRequestOptions::default(),
                    &o(),
                )
                .await,
        );
        let kinds: Vec<DiffLineKind> = file
            .diff
            .hunks
            .iter()
            .flat_map(|h| h.lines.iter().map(|l| l.kind))
            .collect();
        assert_eq!(kinds, [DiffLineKind::Del, DiffLineKind::Add]);
        assert_eq!(file.words.map(|w| w.len()), Some(1));
        s.dispose().await;
    });
}

#[test]
fn file_history_follows_a_rename() {
    run(async {
        let env = IsolatedGitEnv::new();
        let repo = ScenarioName::Renames.build(&env).unwrap();
        let s = real_session(&repo).await;
        let page = must(
            FileHistoryService::default()
                .page(&s, &p("new-name.txt"), None, None, &o())
                .await,
        );
        let rows: Vec<(FileHistoryStatus, &str, Option<&str>)> = page
            .items
            .iter()
            .map(|e| {
                (
                    e.status,
                    e.path.as_str(),
                    e.previous_path.as_ref().map(RepoRelativePath::as_str),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                (
                    FileHistoryStatus::Renamed,
                    "new-name.txt",
                    Some("old-name.txt")
                ),
                (FileHistoryStatus::Added, "old-name.txt", None),
            ]
        );
        s.dispose().await;
    });
}

#[test]
fn decodes_utf16_and_crlf_blobs_written_by_git() {
    run(async {
        let env = IsolatedGitEnv::new();
        let repo = RepoFixture::in_env(&env)
            .commit(
                "a",
                CommitOptions::default()
                    .file(
                        "utf16 le.txt",
                        encode_text("héllo\r\nwörld\r\n", "utf-16le", true),
                    )
                    .file(
                        "utf16be.txt",
                        encode_text("plain words in big endian\n", "utf-16be", false),
                    ),
            )
            .build()
            .unwrap();
        let s = real_session(&repo).await;
        let blobs = gitaverse_app_queries::BlobService::default();
        let head = Revspec::parse("HEAD").unwrap();
        let cap = BlobReadRequest { max_bytes: 1 << 16 };
        let le = must(blobs.read(&s, &head, &p("utf16 le.txt"), &cap, &o()).await)
            .text
            .unwrap();
        assert_eq!(le.encoding, TextEncodingName::Utf16Le);
        assert!(le.bom);
        assert_eq!(le.content, "héllo\r\nwörld\r\n");
        assert_eq!(le.eol, EolStyle::Crlf);
        let be = must(blobs.read(&s, &head, &p("utf16be.txt"), &cap, &o()).await)
            .text
            .unwrap();
        assert_eq!(be.encoding, TextEncodingName::Utf16Be);
        assert_eq!(be.content, "plain words in big endian\n");
        s.dispose().await;

        let crlf_repo = ScenarioName::Crlf.build(&env).unwrap();
        let crlf = real_session(&crlf_repo).await;
        let small = BlobReadRequest { max_bytes: 100 };
        let win = must(
            blobs
                .read(&crlf, &head, &p("windows.txt"), &small, &o())
                .await,
        );
        assert_eq!(win.text.unwrap().eol, EolStyle::Crlf);
        let mixed = must(
            blobs
                .read(&crlf, &head, &p("mixed.txt"), &small, &o())
                .await,
        );
        assert_eq!(mixed.text.unwrap().eol, EolStyle::Mixed);
        crlf.dispose().await;
    });
}

#[test]
fn search_by_s_finds_the_fixture_change() {
    run(async {
        let env = IsolatedGitEnv::new();
        let repo = RepoFixture::in_env(&env)
            .commit(
                "a",
                CommitOptions::with_files([("src/x.ts", "const a = 1;\n")]),
            )
            .commit(
                "needle",
                CommitOptions::with_files([("src/x.ts", "const a = 1;\nconst needle = 2;\n")]),
            )
            .commit(
                "c",
                CommitOptions::with_files([(
                    "other.txt",
                    "needle in a comment? no: message only\n",
                )]),
            )
            .build()
            .unwrap();
        let s = real_session(&repo).await;
        let search = CommitSearchService::default();
        let plain = must(
            search
                .search(
                    &s,
                    &CommitQuery {
                        pickaxe: Some(Pickaxe {
                            text: "const needle".into(),
                            regex: false,
                        }),
                        ..CommitQuery::default()
                    },
                    None,
                    None,
                    &o(),
                )
                .await,
        );
        let oids: Vec<Oid> = plain.items.iter().map(|c| c.oid.clone()).collect();
        assert_eq!(oids, [oid(&repo, "needle")]);
        let regex = must(
            search
                .search(
                    &s,
                    &CommitQuery {
                        pickaxe: Some(Pickaxe {
                            text: "needle = [0-9]".into(),
                            regex: true,
                        }),
                        ..CommitQuery::default()
                    },
                    None,
                    None,
                    &o(),
                )
                .await,
        );
        let oids: Vec<Oid> = regex.items.iter().map(|c| c.oid.clone()).collect();
        assert_eq!(oids, [oid(&repo, "needle")]);
        s.dispose().await;
    });
}

#[test]
fn paging_all_refs_continues_one_walk_in_the_order_of_a_single_walk() {
    use gitaverse_app_queries::QueryServiceDeps;
    use gitaverse_git_fixtures::{BranchOptions, CheckoutOptions, MergeOptions, TagOptions};
    use gitaverse_ports::CommitRefs;
    run(async {
        let env = IsolatedGitEnv::new();
        let file = |n: &str| CommitOptions::with_files([(format!("{n}.txt"), format!("{n}\n"))]);
        let mut b = RepoFixture::in_env(&env).commit("a", file("a"));
        for i in 0..4 {
            b = b.commit(format!("m{i}"), file(&format!("m{i}")));
        }
        b = b
            .branch("topic", BranchOptions::at("m1"))
            .checkout("topic", CheckoutOptions::default())
            .commit("t1", file("t1"))
            .commit("t2", file("t2"))
            .checkout("main", CheckoutOptions::default())
            .commit("m4", file("m4"))
            .merge(
                ["topic"],
                MergeOptions {
                    no_ff: true,
                    ..MergeOptions::label("merge")
                },
            )
            .branch("side", BranchOptions::at("m2"))
            .checkout("side", CheckoutOptions::default())
            .commit("s1", file("s1"))
            .commit("s2", file("s2"))
            .tag("v0", TagOptions::at("a"))
            .checkout("main", CheckoutOptions::default())
            .commit("m5", file("m5"));
        let repo = b.build().unwrap();
        let s = real_session(&repo).await;
        let q = CommitQuery {
            refs: Some(CommitRefs::All),
            ..CommitQuery::default()
        };
        let whole: Vec<Oid> = must(
            CommitSearchService::default()
                .search(&s, &q, None, Some(1000), &o())
                .await,
        )
        .items
        .into_iter()
        .map(|c| c.oid)
        .collect();
        assert_eq!(whole.len(), 12);
        let clock: Arc<dyn TimerSource> = Arc::new(s.clock.clone());
        let search = CommitSearchService::new(QueryServiceDeps { clock: Some(clock) });
        for size in [1, 2, 3, 5] {
            let mut paged: Vec<Oid> = Vec::new();
            let mut cursor: Option<String> = None;
            loop {
                let page = must(
                    search
                        .search(&s, &q, cursor.as_deref(), Some(size), &o())
                        .await,
                );
                paged.extend(page.items.into_iter().map(|c| c.oid));
                cursor = page.next;
                if cursor.is_none() {
                    break;
                }
            }
            assert_eq!(paged, whole, "page size {size}");
            assert_eq!(search.open_walks(), 0);
        }
        s.dispose().await;
    });
}
