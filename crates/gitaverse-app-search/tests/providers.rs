//! Port of `search/providers.test.ts`: the built-in providers over test sessions
//! (`gitaverse_application_testing::queries::session_of`) and fakes of the registries.
//!
//! TS replaces engine methods on a derived session (`Object.create(s, { engine })`); here the
//! session's recorded engine answers in their place through a hook (`Recorder::hook`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "tests: assertions"
)]

mod support;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gitaverse_app_commands::{CancellationClass, CommandCategory, CommandDescriptor};
use gitaverse_app_queries::{QuerySession, RefsService, RefsView};
use gitaverse_app_search::{
    ChangeCallback, CommandList, CommandProviderOptions, FileLister, FileProviderOptions,
    ListEntries, ListProviderOptions, RefsSource, RegistryView, RegistryViewEvent, SearchEntry,
    SearchKind, SearchProvider, SearchScope, SearchSession, base_name, branch_provider,
    command_provider, file_provider, list_provider, repo_provider, tag_provider, worktree_provider,
};
use gitaverse_app_session::{RepoSummary, SessionVisibility};
use gitaverse_application_testing::queries::{QueryTestSession, branchy, repo_builder, session_of};
use gitaverse_domain::{ChangeArea, RepoId};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Release, Result,
};
use gitaverse_testing::read_model::{ScenarioBuilder, files};
use support::{cancelled, code, must, o, run};

async fn open(b: ScenarioBuilder) -> QueryTestSession {
    session_of(b.build(), None).await
}

async fn entries_of(p: &Arc<dyn SearchProvider>, s: Option<&SearchSession>) -> Vec<SearchEntry> {
    must(p.list(s, &o()).await)
}

fn refs() -> Arc<dyn RefsSource> {
    Arc::new(RefsService::default())
}

fn failed(code: ErrorCode) -> AppError {
    AppError::new(code, Message::new("x", "x"))
}

// --- baseName ------------------------------------------------------------------------------------

#[test]
fn base_name_handles_both_separators_trailing_separators_and_roots() {
    assert_eq!(base_name("/home/me/project"), "project");
    assert_eq!(base_name("C:\\Users\\me\\project\\"), "project");
    assert_eq!(base_name("project"), "project");
    assert_eq!(base_name("/"), "/");
    assert_eq!(base_name(""), "");
    assert_eq!(base_name("/a//b//"), "b");
}

// --- branchProvider and tagProvider --------------------------------------------------------------

#[test]
fn lists_local_and_remote_branches_marking_the_current_one() {
    run(async {
        let s = open(branchy()).await;
        let entries = entries_of(&branch_provider(refs()), Some(s.core())).await;
        let by_id: HashMap<&str, &SearchEntry> =
            entries.iter().map(|e| (e.id.as_str(), e)).collect();
        let main = by_id["refs/heads/main"];
        assert_eq!(main.kind, SearchKind::Branch);
        assert_eq!(main.label, "main");
        assert_eq!(main.detail.as_deref(), Some("current"));
        let feature = by_id["refs/heads/feature"];
        assert_eq!(feature.label, "feature");
        assert_eq!(feature.detail.as_deref(), Some("local"));
        let remote = by_id["refs/remotes/origin/main"];
        assert_eq!(remote.label, "origin/main");
        assert_eq!(remote.detail.as_deref(), Some("remote"));
        assert!(entries.iter().all(|e| e.kind == SearchKind::Branch));
        assert!(!entries.iter().any(|e| e.id.starts_with("refs/tags/")));
        s.dispose().await;
    });
}

#[test]
fn lists_tags() {
    run(async {
        let s = open(branchy()).await;
        let entries = entries_of(&tag_provider(refs()), Some(s.core())).await;
        assert_eq!(
            entries,
            [SearchEntry::new(SearchKind::Tag, "refs/tags/v1", "v1").with_detail("tag")]
        );
        s.dispose().await;
    });
}

#[test]
fn refreshes_on_the_refs_areas_and_head_for_branches() {
    let r = refs();
    assert_eq!(
        branch_provider(Arc::clone(&r)).areas(),
        Some(&[ChangeArea::Refs, ChangeArea::Head][..])
    );
    assert_eq!(
        tag_provider(Arc::clone(&r)).areas(),
        Some(&[ChangeArea::Refs][..])
    );
    assert_eq!(branch_provider(r).scope(), SearchScope::Repo);
}

#[test]
fn lists_nothing_without_a_session() {
    run(async {
        assert!(entries_of(&branch_provider(refs()), None).await.is_empty());
        assert!(entries_of(&tag_provider(refs()), None).await.is_empty());
    });
}

struct FailingRefs;

impl RefsSource for FailingRefs {
    fn list<'a>(
        &'a self,
        _session: &'a QuerySession,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Arc<RefsView>>> {
        Box::pin(std::future::ready(Err(AppError::cancelled())))
    }
}

#[test]
fn passes_engine_failures_through() {
    run(async {
        let s = open(branchy()).await;
        let failing: Arc<dyn RefsSource> = Arc::new(FailingRefs);
        let r = branch_provider(Arc::clone(&failing))
            .list(Some(s.core()), &o())
            .await;
        assert_eq!(code(r), ErrorCode::Cancelled);
        let t = tag_provider(failing).list(Some(s.core()), &o()).await;
        assert!(t.is_err());
        s.dispose().await;
    });
}

// --- fileProvider --------------------------------------------------------------------------------

async fn nested() -> QueryTestSession {
    open(repo_builder().commit(
        "c",
        files(&[
            ("README.md", "x\n"),
            ("src/app/main.ts", "x\n"),
            ("src/app/util.ts", "x\n"),
            ("src/index.ts", "x\n"),
            ("docs/a/b/c/deep.md", "x\n"),
            ("Ünï/日本語.txt", "x\n"),
        ]),
    ))
    .await
}

fn files_with(o: FileProviderOptions) -> Arc<dyn SearchProvider> {
    file_provider(o)
}

#[test]
fn walks_the_tree_at_head_into_sorted_repository_paths() {
    run(async {
        let s = nested().await;
        let entries = entries_of(&files_with(FileProviderOptions::default()), Some(s.core())).await;
        let ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "README.md",
                "docs/a/b/c/deep.md",
                "src/app/main.ts",
                "src/app/util.ts",
                "src/index.ts",
                // Sorted by code unit.
                "Ünï/日本語.txt",
            ]
        );
        assert!(
            entries
                .iter()
                .all(|e| e.kind == SearchKind::File && e.label == e.id)
        );
        s.dispose().await;
    });
}

#[test]
fn is_independent_of_the_concurrency_setting() {
    run(async {
        let s = nested().await;
        let one = entries_of(
            &files_with(FileProviderOptions {
                concurrency: Some(1),
                ..FileProviderOptions::default()
            }),
            Some(s.core()),
        )
        .await;
        let many = entries_of(
            &files_with(FileProviderOptions {
                concurrency: Some(16),
                ..FileProviderOptions::default()
            }),
            Some(s.core()),
        )
        .await;
        assert_eq!(many, one);
        s.dispose().await;
    });
}

#[test]
fn stops_at_max_files() {
    run(async {
        let s = nested().await;
        let entries = entries_of(
            &files_with(FileProviderOptions {
                max_files: Some(2),
                ..FileProviderOptions::default()
            }),
            Some(s.core()),
        )
        .await;
        assert_eq!(entries.len(), 2);
        s.dispose().await;
    });
}

#[test]
fn has_no_files_on_an_unborn_branch() {
    run(async {
        let s = open(repo_builder()).await;
        assert!(
            entries_of(&files_with(FileProviderOptions::default()), Some(s.core()))
                .await
                .is_empty()
        );
        s.dispose().await;
    });
}

#[test]
fn refreshes_when_head_changes() {
    assert_eq!(
        files_with(FileProviderOptions::default()).areas(),
        Some(&[ChangeArea::Head][..])
    );
}

#[test]
fn file_provider_lists_nothing_without_a_session() {
    run(async {
        assert!(
            entries_of(&files_with(FileProviderOptions::default()), None)
                .await
                .is_empty()
        );
    });
}

struct Listing(Result<Vec<String>>);

impl FileLister for Listing {
    fn list<'a>(
        &'a self,
        _session: &'a SearchSession,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(std::future::ready(self.0.clone()))
    }
}

#[test]
fn uses_an_injected_listing_and_still_applies_max_files() {
    run(async {
        let s = nested().await;
        let p = files_with(FileProviderOptions {
            list: Some(Arc::new(Listing(Ok(vec![
                "x".to_owned(),
                "y".to_owned(),
                "z".to_owned(),
            ])))),
            max_files: Some(2),
            ..FileProviderOptions::default()
        });
        let ids: Vec<String> = entries_of(&p, Some(s.core()))
            .await
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, ["x", "y"]);
        let failing = files_with(FileProviderOptions {
            list: Some(Arc::new(Listing(Err(AppError::cancelled())))),
            ..FileProviderOptions::default()
        });
        assert!(failing.list(Some(s.core()), &o()).await.is_err());
        s.dispose().await;
    });
}

#[test]
fn fails_with_cancelled_when_the_signal_is_aborted() {
    run(async {
        let s = nested().await;
        let r = files_with(FileProviderOptions::default())
            .list(Some(s.core()), &cancelled())
            .await;
        assert_eq!(code(r), ErrorCode::Cancelled);
        s.dispose().await;
    });
}

#[test]
fn fails_when_the_tree_cannot_be_read() {
    run(async {
        let s = nested().await;
        s.recorder.hook(
            "blob.lsTree",
            Arc::new(|_| Box::pin(async { Some(Err(failed(ErrorCode::GitFailed))) })),
        );
        let r = files_with(FileProviderOptions::default())
            .list(Some(s.core()), &o())
            .await;
        assert_eq!(code(r), ErrorCode::GitFailed);
        s.dispose().await;
    });
}

#[test]
fn fails_when_head_cannot_be_read() {
    run(async {
        let s = nested().await;
        s.recorder.hook(
            "discovery.head",
            Arc::new(|_| Box::pin(async { Some(Err(failed(ErrorCode::NotARepository))) })),
        );
        let r = files_with(FileProviderOptions::default())
            .list(Some(s.core()), &o())
            .await;
        s.recorder.unhook("discovery.head");
        assert_eq!(code(r), ErrorCode::NotARepository);
        s.dispose().await;
    });
}

#[test]
fn stops_walking_when_cancelled_midway() {
    run(async {
        let s = nested().await;
        let c = CancellationToken::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let (cancel, counter) = (c.clone(), Arc::clone(&calls));
        // TS aborts right after the first `lsTree` answered; the hook runs just before the read
        // model answers, which the walk observes the same way.
        s.recorder.before("blob.lsTree", move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            cancel.cancel();
            std::future::ready(())
        });
        let r = files_with(FileProviderOptions {
            concurrency: Some(1),
            ..FileProviderOptions::default()
        })
        .list(Some(s.core()), &CallOptions::with_cancel(c))
        .await;
        assert_eq!(code(r), ErrorCode::Cancelled);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        s.dispose().await;
    });
}

// --- commandProvider -----------------------------------------------------------------------------

/// TS uses the categories `ref` and `remote`, which are not command categories (the test casts
/// them); the Rust enum only has the real ones.
fn descriptors() -> Vec<CommandDescriptor> {
    vec![
        CommandDescriptor {
            command_type: "branch.create".to_owned(),
            category: CommandCategory::Local,
            undoable: true,
            cancellable: CancellationClass::QueuedOnly,
        },
        CommandDescriptor {
            command_type: "sync-all_now".to_owned(),
            category: CommandCategory::Network,
            undoable: false,
            cancellable: CancellationClass::Cooperative,
        },
    ]
}

struct Registry(Mutex<Vec<CommandDescriptor>>);

impl CommandList for Registry {
    fn list(&self) -> Vec<CommandDescriptor> {
        self.0.lock().unwrap().clone()
    }
}

#[test]
fn lists_the_registry_with_category_detail_and_words_from_the_type() {
    run(async {
        let p = command_provider(
            Arc::new(Registry(Mutex::new(descriptors()))),
            CommandProviderOptions::default(),
        );
        assert_eq!(p.scope(), SearchScope::Global);
        assert_eq!(
            entries_of(&p, None).await,
            [
                SearchEntry::new(SearchKind::Command, "branch.create", "branch.create")
                    .with_detail("local")
                    .with_keywords(["branch", "create"]),
                SearchEntry::new(SearchKind::Command, "sync-all_now", "sync-all_now")
                    .with_detail("network")
                    .with_keywords(["sync", "all", "now"]),
            ]
        );
    });
}

#[test]
fn reads_the_registry_on_every_listing_and_applies_title_of() {
    run(async {
        let registry = Arc::new(Registry(Mutex::new(Vec::new())));
        let p = command_provider(
            Arc::clone(&registry) as Arc<dyn CommandList>,
            CommandProviderOptions {
                title_of: Some(Arc::new(|t: &str| t.to_uppercase())),
            },
        );
        assert!(entries_of(&p, None).await.is_empty());
        *registry.0.lock().unwrap() = descriptors();
        let labels: Vec<String> = entries_of(&p, None)
            .await
            .into_iter()
            .map(|e| e.label)
            .collect();
        assert_eq!(labels, ["BRANCH.CREATE", "SYNC-ALL_NOW"]);
    });
}

// --- repoProvider and worktreeProvider -----------------------------------------------------------

fn summary(path: &str, linked: bool) -> RepoSummary {
    RepoSummary {
        id: RepoId::parse("/common").unwrap(),
        path: path.to_owned(),
        git_dir: format!("{path}/.git"),
        common_dir: "/common".to_owned(),
        worktree_group: "/common".to_owned(),
        is_bare: false,
        is_linked_worktree: linked,
        visibility: SessionVisibility::Visible,
        watching: true,
    }
}

#[derive(Default)]
struct FakeRegistry {
    items: Mutex<Vec<RepoSummary>>,
    listeners: Arc<Mutex<Vec<(u64, RegistryViewEvent, ChangeCallback)>>>,
    next: AtomicUsize,
}

impl FakeRegistry {
    fn emit(&self, event: RegistryViewEvent) {
        let callbacks: Vec<ChangeCallback> = self
            .listeners
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, e, _)| *e == event)
            .map(|(_, _, f)| Arc::clone(f))
            .collect();
        for f in callbacks {
            f();
        }
    }
}

impl RegistryView for FakeRegistry {
    fn list(&self) -> Vec<RepoSummary> {
        self.items.lock().unwrap().clone()
    }

    fn on(&self, event: RegistryViewEvent, f: ChangeCallback) -> Release {
        let id = self.next.fetch_add(1, Ordering::SeqCst) as u64;
        self.listeners.lock().unwrap().push((id, event, f));
        let listeners = Arc::clone(&self.listeners);
        Release::new(move || listeners.lock().unwrap().retain(|(l, _, _)| *l != id))
    }
}

#[test]
fn separates_repositories_from_linked_worktrees() {
    run(async {
        let reg = Arc::new(FakeRegistry::default());
        *reg.items.lock().unwrap() = vec![
            summary("/work/app", false),
            summary("/work/app-fix", true),
            summary("C:\\w\\lib\\", false),
        ];
        let view = Arc::clone(&reg) as Arc<dyn RegistryView>;
        assert_eq!(
            entries_of(&repo_provider(Arc::clone(&view)), None).await,
            [
                SearchEntry::new(SearchKind::Repo, "/work/app", "app").with_detail("/work/app"),
                SearchEntry::new(SearchKind::Repo, "C:\\w\\lib\\", "lib")
                    .with_detail("C:\\w\\lib\\"),
            ]
        );
        assert_eq!(
            entries_of(&worktree_provider(view), None).await,
            [
                SearchEntry::new(SearchKind::Worktree, "/work/app-fix", "app-fix")
                    .with_detail("/work/app-fix")
            ]
        );
    });
}

#[test]
fn subscribes_to_opened_and_closed_events_and_releases_both() {
    let reg = Arc::new(FakeRegistry::default());
    let view = Arc::clone(&reg) as Arc<dyn RegistryView>;
    let n = Arc::new(AtomicUsize::new(0));
    let count = |n: &Arc<AtomicUsize>| -> ChangeCallback {
        let n = Arc::clone(n);
        Arc::new(move || {
            n.fetch_add(1, Ordering::SeqCst);
        })
    };
    let r = repo_provider(Arc::clone(&view))
        .subscribe(count(&n))
        .expect("subscribes");
    reg.emit(RegistryViewEvent::Opened);
    reg.emit(RegistryViewEvent::Closed);
    assert_eq!(n.load(Ordering::SeqCst), 2);
    r.release();
    reg.emit(RegistryViewEvent::Opened);
    assert_eq!(n.load(Ordering::SeqCst), 2);
    let w = worktree_provider(view)
        .subscribe(count(&n))
        .expect("subscribes");
    reg.emit(RegistryViewEvent::Closed);
    assert_eq!(n.load(Ordering::SeqCst), 3);
    w.release();
    assert_eq!(RegistryViewEvent::Opened.name(), "repo.opened");
    assert_eq!(RegistryViewEvent::Closed.name(), "repo.closed");
}

// --- listProvider --------------------------------------------------------------------------------

#[test]
fn lists_the_entries_of_a_function_sync_or_async_as_a_global_provider() {
    run(async {
        let sync = list_provider(ListProviderOptions {
            name: "settings".to_owned(),
            kind: SearchKind::Setting,
            entries: ListEntries::Sync(Arc::new(|_| {
                vec![SearchEntry::new(SearchKind::Setting, "ui.theme", "Theme")]
            })),
            subscribe: None,
        });
        assert_eq!(sync.scope(), SearchScope::Global);
        assert_eq!(sync.kind(), SearchKind::Setting);
        let ids: Vec<String> = entries_of(&sync, None)
            .await
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, ["ui.theme"]);
        let async_p = list_provider(ListProviderOptions {
            name: "profiles".to_owned(),
            kind: SearchKind::Profile,
            entries: ListEntries::Async(Arc::new(|_| {
                Box::pin(async { vec![SearchEntry::new(SearchKind::Profile, "work", "Work")] })
            })),
            subscribe: None,
        });
        let ids: Vec<String> = entries_of(&async_p, None)
            .await
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, ["work"]);
    });
}

#[test]
fn honours_cancellation_and_forwards_subscribe() {
    run(async {
        let subscribed = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&subscribed);
        let p = list_provider(ListProviderOptions {
            name: "x".to_owned(),
            kind: SearchKind::Setting,
            entries: ListEntries::Sync(Arc::new(|_| Vec::new())),
            subscribe: Some(Arc::new(move |_| {
                flag.store(true, Ordering::SeqCst);
                Release::new(|| {})
            })),
        });
        assert_eq!(code(p.list(None, &cancelled()).await), ErrorCode::Cancelled);
        let sub = p.subscribe(Arc::new(|| {}));
        assert!(sub.is_some());
        assert!(subscribed.load(Ordering::SeqCst));
        let plain = list_provider(ListProviderOptions {
            name: "y".to_owned(),
            kind: SearchKind::Setting,
            entries: ListEntries::Sync(Arc::new(|_| Vec::new())),
            subscribe: None,
        });
        assert!(plain.subscribe(Arc::new(|| {})).is_none());
    });
}
