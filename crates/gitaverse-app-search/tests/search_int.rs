//! Port of `search/search.int.test.ts`: the search index and the author index on real
//! repositories (`gitaverse-git-fixtures`) through the real git CLI engine: provider listings,
//! incremental updates driven by real commands, the command registry, author filter patterns
//! that git itself accepts, and a 100k-path index.
//!
//! As TS, each test opens the local stack of `gitaverse-application-testing`
//! (`open_local_stack`: the real local handlers, journal and session refresh) and drives the
//! index with real local commands: `branch.create`, `tag.create` and `branch.checkout` through
//! the local services, undo through the journal. `stage` and `commit` run through
//! `LocalStack::run` with the command types the services run (their request types are root
//! items of `gitaverse-app-local`, which is not an edge of this crate, rust-port-plan.md §3).
//! TS waits for the background refreshes with `waitFor`; `wait_for` drives the index's task set
//! until idle and polls the condition the same way. TS shares one isolated git environment
//! across the file; each Rust test makes its own.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::default_trait_access,
    reason = "real-git integration tests: assertions, fixture repositories on disk, timing; the \
              local services' request types are `Default::default()` because they are root items \
              of `gitaverse-app-local`, not a dependency of this crate"
)]

mod support;

use std::ops::Deref;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gitaverse_app_commands::RunOptions;
use gitaverse_app_queries::{CommitSearchService, QuerySession, RefsService};
use gitaverse_app_search::{
    AuthorIndex, AuthorIndexOptions, AuthorTeam, CommandList, CommandProviderOptions,
    FileProviderOptions, SearchIndex, SearchIndexOptions, SearchKind, SearchQueryOptions,
    branch_provider, command_provider, file_provider, tag_provider,
};
use gitaverse_application_testing::{LocalStack, open_local_stack};
use gitaverse_domain::RepoId;
use gitaverse_git_fixtures::{
    BranchOptions, CheckoutOptions, CommitOptions, IsolatedGitEnv, RepoFixture, RepoFixtureBuilder,
    TagOptions,
};
use gitaverse_ports::{CommitQuery, CommitRefs};
use serde_json::json;
use support::{FakeProvider, entry, ids, must, o, run};

/// The local stack of one test and the isolated environment its repository lives in (TS
/// `LocalStack`; the environment is dropped last).
struct Stack {
    stack: LocalStack,
    _env: IsolatedGitEnv,
}

impl Deref for Stack {
    type Target = LocalStack;

    fn deref(&self) -> &LocalStack {
        &self.stack
    }
}

impl Stack {
    fn core(&self) -> &QuerySession {
        self.stack.session.core()
    }

    fn id(&self) -> RepoId {
        self.stack.session.id.clone()
    }

    async fn dispose(self) {
        self.stack.dispose().await;
    }
}

async fn open(build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder) -> Stack {
    let env = IsolatedGitEnv::new();
    let stack = open_local_stack(build(RepoFixture::in_env(&env))).await;
    Stack { stack, _env: env }
}

fn ro() -> RunOptions {
    RunOptions::default()
}

/// Drives the index until idle and polls `cond` until it holds (TS `waitFor`, 5 s).
async fn wait_for(index: &impl Idle, cond: impl Fn() -> bool, what: &str) {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        index.idle().await;
        if cond() {
            return;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}");
        smol::Timer::after(Duration::from_millis(10)).await;
    }
}

/// The indexes `wait_for` drives.
trait Idle {
    async fn idle(&self);
}

impl Idle for SearchIndex {
    async fn idle(&self) {
        self.when_idle().await;
    }
}

impl Idle for AuthorIndex {
    async fn idle(&self) {
        self.when_idle().await;
    }
}

fn index_for(s: &Stack) -> SearchIndex {
    let refs = Arc::new(RefsService::default());
    must(SearchIndex::new(SearchIndexOptions {
        providers: vec![
            branch_provider(Arc::clone(&refs) as Arc<_>),
            tag_provider(refs),
            file_provider(FileProviderOptions::default()),
            command_provider(
                Arc::clone(&s.registry) as Arc<dyn CommandList>,
                CommandProviderOptions::default(),
            ),
        ],
        ..SearchIndexOptions::default()
    }))
}

fn only(kind: SearchKind) -> SearchQueryOptions {
    SearchQueryOptions {
        kinds: Some(vec![kind]),
        ..SearchQueryOptions::default()
    }
}

fn base(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit(
        "a",
        CommitOptions::with_files([
            ("README.md", "hello\n"),
            ("src/app/main.ts", "x\n"),
            ("src/app/util.ts", "x\n"),
            ("docs/guide.md", "x\n"),
            ("notes with spaces.txt", "x\n"),
            ("-dash.txt", "x\n"),
            ("src/日本語.ts", "x\n"),
        ]),
    )
    .tag("v1", TagOptions::at("a"))
    .tag("v2-annotated", TagOptions::at("a").message("release 2"))
    .branch("feature/login", BranchOptions::at("a"))
    .branch("topic", BranchOptions::at("a"))
}

// --- SearchIndex on a real repository ------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn indexes_branches_tags_files_and_commands_and_finds_them_fuzzily() {
    run(async {
        let s = open(base).await;
        s.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let index = index_for(&s);
        let r = must(index.rebuild(Some(s.core()), &o()).await);
        assert!(r.failures.is_empty(), "{:?}", r.failures);
        assert_eq!(
            ids(&index.query("login", &only(SearchKind::Branch))),
            ["refs/heads/feature/login"]
        );
        assert!(
            ids(&index.query("om", &only(SearchKind::Branch)))
                .contains(&"refs/remotes/origin/main".to_owned())
        );
        assert_eq!(
            ids(&index.query("v2", &only(SearchKind::Tag))),
            ["refs/tags/v2-annotated"]
        );
        assert_eq!(
            ids(&index.query("mainTs", &only(SearchKind::File)))[0],
            "src/app/main.ts"
        );
        assert_eq!(
            ids(&index.query("日本", &only(SearchKind::File))),
            ["src/日本語.ts"]
        );
        assert_eq!(
            ids(&index.query("with spaces", &only(SearchKind::File))),
            ["notes with spaces.txt"]
        );
        assert_eq!(
            ids(&index.query("dash", &only(SearchKind::File))),
            ["-dash.txt"]
        );
        let commands = ids(&index.query("branch", &only(SearchKind::Command)));
        assert!(commands.contains(&"branch.create".to_owned()));
        assert!(commands.contains(&"branch.delete".to_owned()));
        let hits = index.query("guide", &only(SearchKind::File));
        assert_eq!(hits[0].entry.repo.as_ref(), Some(&s.id()));
        assert_eq!(hits[0].ranges, [(5, 10)]);
        assert_eq!(index.size_of(SearchKind::File), 7);
        drop(index);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn follows_real_commands_branches_appear_and_disappear_undo_included() {
    run(async {
        let s = open(base).await;
        let index = index_for(&s);
        must(index.rebuild(Some(s.core()), &o()).await);
        assert!(index.query("hotfix", &only(SearchKind::Branch)).is_empty());
        must(
            s.services
                .branch
                .create(&s.session, "hotfix/urgent", &Default::default(), &ro())
                .await,
        );
        wait_for(
            &index,
            || index.query("hotfix", &only(SearchKind::Branch)).len() == 1,
            "branch to appear",
        )
        .await;
        must(s.undo().await);
        wait_for(
            &index,
            || index.query("hotfix", &only(SearchKind::Branch)).is_empty(),
            "branch to vanish",
        )
        .await;
        must(
            s.services
                .tag
                .create(&s.session, "v3", &Default::default(), &ro())
                .await,
        );
        wait_for(
            &index,
            || index.query("v3", &only(SearchKind::Tag)).len() == 1,
            "tag to appear",
        )
        .await;
        drop(index);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn picks_up_files_of_a_new_commit_and_marks_the_new_current_branch() {
    run(async {
        let s = open(base).await;
        let index = index_for(&s);
        must(index.rebuild(Some(s.core()), &o()).await);
        s.write("src/fresh.ts", "y\n");
        must(s.run("stage", json!({ "paths": ["src/fresh.ts"] })).await);
        must(s.run("commit", json!({ "message": "Add fresh" })).await);
        wait_for(
            &index,
            || index.query("fresh.ts", &only(SearchKind::File)).len() == 1,
            "file to appear",
        )
        .await;
        // `policy: refuse` is the default checkout policy.
        must(
            s.services
                .branch
                .checkout(&s.session, "topic", &Default::default(), &ro())
                .await,
        );
        wait_for(
            &index,
            || {
                index
                    .query("topic", &only(SearchKind::Branch))
                    .first()
                    .and_then(|h| h.entry.detail.as_deref())
                    == Some("current")
            },
            "topic to become current",
        )
        .await;
        drop(index);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn leaves_out_the_entries_of_other_repositories_and_of_forgotten_ones() {
    run(async {
        let s = open(base).await;
        let index = index_for(&s);
        must(index.rebuild(Some(s.core()), &o()).await);
        let in_repo = |repo: RepoId, kind: SearchKind| SearchQueryOptions {
            repo: Some(repo),
            kinds: Some(vec![kind]),
            ..SearchQueryOptions::default()
        };
        assert_eq!(
            index
                .query("topic", &in_repo(s.id(), SearchKind::Branch))
                .len(),
            1
        );
        let other = RepoId::parse("other-repo").unwrap();
        assert!(
            index
                .query("topic", &in_repo(other.clone(), SearchKind::Branch))
                .is_empty()
        );
        // Commands are not tied to a repository and stay visible in any context.
        assert!(
            !index
                .query("branch", &in_repo(other, SearchKind::Command))
                .is_empty()
        );
        index.forget(&s.id());
        assert!(index.query("topic", &only(SearchKind::Branch)).is_empty());
        drop(index);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn indexes_an_empty_repository_unborn_head_without_files_or_branches() {
    run(async {
        let s = open(|b| b).await;
        let index = index_for(&s);
        let r = must(index.rebuild(Some(s.core()), &o()).await);
        assert!(r.failures.is_empty(), "{:?}", r.failures);
        assert_eq!(index.size_of(SearchKind::File), 0);
        assert_eq!(index.size_of(SearchKind::Branch), 0);
        drop(index);
        s.dispose().await;
    });
}

/// No git involved (TS keeps it in this file): not ignored.
#[test]
fn indexes_100_000_paths_and_answers_queries_quickly() {
    run(async {
        let dirs = [
            "src",
            "lib",
            "packages/core",
            "packages/ui",
            "docs/guide",
            "test/unit",
            "test/e2e",
        ];
        let paths: Vec<String> = (0..100_000)
            .map(|i| {
                let d = dirs[i % dirs.len()];
                let ext = if i % 3 == 0 { "ts" } else { "tsx" };
                format!("{d}/module-{}/component{i}.{ext}", i % 997)
            })
            .collect();
        let index = SearchIndex::default();
        must(
            index.register(
                FakeProvider::new(
                    "files",
                    SearchKind::File,
                    paths.iter().map(|p| entry(SearchKind::File, p)).collect(),
                )
                .dyn_(),
            ),
        )
        .detach();
        index.when_idle().await;
        assert_eq!(index.size(), 100_000);
        for q in ["comp1234", "pkgui", "src", "tsx", "e2e c99", "zzzz", "a"] {
            let t0 = Instant::now();
            let hits = index.query(
                q,
                &SearchQueryOptions {
                    limit: Some(50),
                    ..SearchQueryOptions::default()
                },
            );
            // Only guards against algorithmic blow-ups (debug builds and parallel runs slow this
            // down a lot); the TS bench measures the real numbers.
            assert!(t0.elapsed().as_secs() < 10, "query {q}");
            assert!(hits.len() <= 50);
        }
        let top = ids(&index.query(
            "component99999",
            &SearchQueryOptions {
                limit: Some(1),
                ..SearchQueryOptions::default()
            },
        ));
        assert_eq!(top.len(), 1);
        assert!(top[0].contains("component99999."), "{top:?}");
    });
}

// --- AuthorIndex on a real repository ------------------------------------------------------------

fn authored(file: &str, content: &str, name: &str, email: &str) -> CommitOptions {
    CommitOptions::with_files([(file, content)]).author(name, email)
}

fn authors(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit(
        "a1",
        authored("a.txt", "1\n", "Ann Smith", "ann@example.com"),
    )
    .commit(
        "a2",
        authored("a.txt", "2\n", "ann smith", "ANN@Example.com"),
    )
    .commit(
        "a3",
        authored("a.txt", "3\n", "Ann Smith", "asmith@work.example"),
    )
    .commit(
        "b1",
        authored("b.txt", "1\n", "Bob Plus", "bob+git@example.com"),
    )
    .commit("c1", authored("c.txt", "1\n", "Cy", "cy@example.com"))
    .commit(
        "h1",
        authored("h.txt", "1\n", "Hat Caret", "h^at.x@example.com"),
    )
    .branch(
        "side",
        BranchOptions {
            at: Some("a1".to_owned()),
            checkout: true,
        },
    )
    .commit("s1", authored("s.txt", "1\n", "Dee", "dee@example.com"))
    .checkout("main", CheckoutOptions::default())
}

#[test]
#[ignore = "real-git"]
fn groups_authors_across_all_branches_case_insensitively_and_by_name() {
    run(async {
        let s = open(authors).await;
        let index = AuthorIndex::default();
        must(index.refresh(s.core(), &o()).await);
        let groups = index.groups(&s.id());
        let got: Vec<(String, u64)> = groups.iter().map(|g| (g.name.clone(), g.commits)).collect();
        assert_eq!(
            got,
            [
                ("Ann Smith".to_owned(), 3),
                ("Bob Plus".to_owned(), 1),
                ("Cy".to_owned(), 1),
                ("Dee".to_owned(), 1),
                ("Hat Caret".to_owned(), 1),
            ]
        );
        assert_eq!(groups[0].emails, ["ann@example.com", "asmith@work.example"]);
        assert!(!index.truncated(&s.id()));
        s.dispose().await;
    });
}

async fn subjects(s: &Stack, filter: &[String]) -> Vec<String> {
    let page = must(
        CommitSearchService::default()
            .search(
                s.core(),
                &CommitQuery {
                    authors: filter.to_vec(),
                    refs: Some(CommitRefs::All),
                    ..CommitQuery::default()
                },
                None,
                None,
                &o(),
            )
            .await,
    );
    let mut out: Vec<String> = page.items.iter().map(|c| c.subject.clone()).collect();
    out.sort();
    out
}

#[test]
#[ignore = "real-git"]
fn produces_patterns_that_git_matches_as_written_for_graph_filters_and_commit_search() {
    run(async {
        let s = open(authors).await;
        let index = AuthorIndex::default();
        must(index.refresh(s.core(), &o()).await);
        for (name, expected) in [
            ("Ann Smith", &["a1", "a2", "a3"][..]),
            ("Bob Plus", &["b1"][..]),
            ("Dee", &["s1"][..]),
            ("Hat Caret", &["h1"][..]),
        ] {
            let groups = index.groups(&s.id());
            let g = groups.iter().find(|x| x.name == name).expect(name);
            assert_eq!(subjects(&s, &g.filter).await, expected, "{name}");
        }
        // A team is the union.
        let team = AuthorIndex::new(AuthorIndexOptions {
            teams: Some(Arc::new(|| {
                vec![AuthorTeam {
                    id: "t".to_owned(),
                    name: "T".to_owned(),
                    members: vec!["Cy".to_owned(), "DEE@example.com".to_owned()],
                }]
            })),
            ..AuthorIndexOptions::default()
        });
        must(team.refresh(s.core(), &o()).await);
        let t = &team.teams(&s.id())[0];
        assert_eq!(subjects(&s, &t.filter).await, ["c1", "s1"]);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn follows_new_commits_when_attached() {
    run(async {
        let s = open(authors).await;
        let index = AuthorIndex::default();
        let _following = index.attach(s.core());
        must(index.refresh(s.core(), &o()).await);
        assert_eq!(index.groups(&s.id()).len(), 5);
        s.git(&["config", "user.name", "Newcomer"]);
        s.git(&["config", "user.email", "new@example.com"]);
        s.write("n.txt", "n\n");
        must(s.run("stage", json!({ "paths": ["n.txt"] })).await);
        must(s.run("commit", json!({ "message": "n" })).await);
        wait_for(
            &index,
            || index.groups(&s.id()).len() == 6,
            "the new author",
        )
        .await;
        s.dispose().await;
    });
}
