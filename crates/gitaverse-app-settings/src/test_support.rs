//! Shared test setup for the settings tests (port of `settings/__fixtures__/harness.ts`).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use gitaverse_app_appstate::OpenTab;
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Release, Result};
use gitaverse_ports::{ClockPort, DocumentStorePort, Platform, VersionedDocument};
use gitaverse_testing::{FakeClock, InMemoryDocumentStore};
use serde_json::Value;

use crate::{GlobalGitConfig, SettingsEvent, SettingsService, SettingsServiceDeps, TabsStore};

type Hook = Box<dyn Fn(&str, &InMemoryDocumentStore) + Send + Sync>;

/// An [`InMemoryDocumentStore`] whose writes can be intercepted, the Rust form of the TS tests
/// that replace `store.write` on the instance.
pub(crate) struct HookedStore {
    pub(crate) inner: Arc<InMemoryDocumentStore>,
    before_write: Mutex<Option<Hook>>,
}

impl HookedStore {
    pub(crate) fn new(inner: Arc<InMemoryDocumentStore>) -> Self {
        Self {
            inner,
            before_write: Mutex::new(None),
        }
    }

    pub(crate) fn set_before_write(
        &self,
        hook: impl Fn(&str, &InMemoryDocumentStore) + Send + Sync + 'static,
    ) {
        *self.before_write.lock().unwrap() = Some(Box::new(hook));
    }
}

impl DocumentStorePort for HookedStore {
    fn read<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<VersionedDocument>>> {
        self.inner.read(name, opts)
    }

    fn write<'a>(
        &'a self,
        name: &'a str,
        doc: &'a Value,
        expected_version: Option<u64>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<u64>> {
        Box::pin(async move {
            if let Some(hook) = self.before_write.lock().unwrap().as_ref() {
                hook(name, &self.inner);
            }
            self.inner.write(name, doc, expected_version, opts).await
        })
    }

    fn watch(&self, name: &str, callback: Box<dyn Fn() + Send + Sync>) -> Release {
        self.inner.watch(name, callback)
    }

    fn append_line<'a>(
        &'a self,
        name: &'a str,
        line: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.append_line(name, line, opts)
    }

    fn read_lines<'a>(
        &'a self,
        name: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<String>>> {
        self.inner.read_lines(name, opts)
    }
}

/// Default call options.
pub(crate) fn o() -> CallOptions {
    CallOptions::default()
}

/// Options whose token is already cancelled.
pub(crate) fn cancelled() -> CallOptions {
    let opts = CallOptions::default();
    opts.cancel.cancel();
    opts
}

/// The error code of a result (panics on `Ok`).
pub(crate) fn code<T: std::fmt::Debug>(r: Result<T>) -> ErrorCode {
    r.unwrap_err().code()
}

/// Runs `f` to completion on the current thread.
pub(crate) fn run<F: Future>(f: F) -> F::Output {
    futures_lite::future::block_on(f)
}

/// Polls every future to completion on the current thread, in order (TS `Promise.all`).
pub(crate) fn join_all<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    run(async move {
        let mut futures: Vec<_> = futures.into_iter().map(Box::pin).collect();
        let mut outputs: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
        futures_lite::future::poll_fn(|cx| {
            let mut pending = false;
            for (f, out) in futures.iter_mut().zip(outputs.iter_mut()) {
                if out.is_none() {
                    match f.as_mut().poll(cx) {
                        std::task::Poll::Ready(v) => *out = Some(v),
                        std::task::Poll::Pending => pending = true,
                    }
                }
            }
            if pending {
                std::task::Poll::Pending
            } else {
                std::task::Poll::Ready(())
            }
        })
        .await;
        outputs.into_iter().map(Option::unwrap).collect()
    })
}

/// Reads a stored document's JSON.
pub(crate) fn stored(store: &InMemoryDocumentStore, name: &str) -> Option<Value> {
    run(store.read(name, &o())).unwrap().map(|d| d.doc)
}

/// Another process changed the document.
pub(crate) fn ext(store: &InMemoryDocumentStore, name: &str, doc: &Value) {
    store.simulate_external_change(name, Some(doc));
}

pub(crate) struct SettingsHarness {
    pub(crate) store: Arc<InMemoryDocumentStore>,
    pub(crate) clock: Arc<FakeClock>,
    pub(crate) settings: Arc<SettingsService>,
}

#[derive(Default)]
pub(crate) struct HarnessOptions {
    pub(crate) store: Option<Arc<InMemoryDocumentStore>>,
    pub(crate) clock: Option<Arc<FakeClock>>,
    pub(crate) platform: Option<Platform>,
    pub(crate) known_commands: Option<Vec<String>>,
}

/// TS `settingsHarness`.
pub(crate) fn settings_harness(opts: HarnessOptions) -> SettingsHarness {
    let store = opts
        .store
        .unwrap_or_else(|| Arc::new(InMemoryDocumentStore::new()));
    let clock = opts.clock.unwrap_or_else(|| Arc::new(FakeClock::new()));
    let known = opts
        .known_commands
        .map(|list| Arc::new(move || list.clone()) as Arc<dyn Fn() -> Vec<String> + Send + Sync>);
    let settings = Arc::new(SettingsService::new(SettingsServiceDeps {
        store: Arc::clone(&store) as Arc<dyn DocumentStorePort>,
        clock: Arc::clone(&clock) as Arc<dyn ClockPort>,
        platform: opts.platform.unwrap_or(Platform::Linux),
        known_commands: known,
    }));
    SettingsHarness {
        store,
        clock,
        settings,
    }
}

/// A harness on a fresh store.
pub(crate) fn harness() -> SettingsHarness {
    settings_harness(HarnessOptions::default())
}

/// A harness on `store` (a second instance on the same store).
pub(crate) fn harness_on(store: &Arc<InMemoryDocumentStore>) -> SettingsHarness {
    settings_harness(HarnessOptions {
        store: Some(Arc::clone(store)),
        ..HarnessOptions::default()
    })
}

/// Lets the services process the store notifications they saw (TS `settle()`: TS reloaded in
/// queued microtasks).
pub(crate) fn settle(settings: &SettingsService) {
    run(settings.reload_pending());
}

/// Records every `settings.changed` event.
pub(crate) struct Tracked {
    seen: Arc<Mutex<Vec<SettingsEvent>>>,
    _sub: Release,
}

impl Tracked {
    pub(crate) fn seen(&self) -> Vec<SettingsEvent> {
        self.seen.lock().unwrap().clone()
    }
}

pub(crate) fn track(settings: &SettingsService) -> Tracked {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let sub = settings
        .events()
        .on(move |e| sink.lock().unwrap().push(e.clone()));
    Tracked { seen, _sub: sub }
}

/// In-memory `TabsStore` with failure injection (TS `FakeTabs`).
#[derive(Default)]
pub(crate) struct FakeTabs {
    pub(crate) tabs: Mutex<Vec<OpenTab>>,
    pub(crate) fail_set: Mutex<Option<AppError>>,
    pub(crate) set_calls: Mutex<usize>,
}

impl FakeTabs {
    pub(crate) fn with(tabs: Vec<OpenTab>) -> Self {
        Self {
            tabs: Mutex::new(tabs),
            ..Self::default()
        }
    }

    pub(crate) fn paths(&self) -> Vec<String> {
        self.tabs
            .lock()
            .unwrap()
            .iter()
            .map(|t| t.repo_path.clone())
            .collect()
    }

    pub(crate) fn set_calls(&self) -> usize {
        *self.set_calls.lock().unwrap()
    }
}

impl TabsStore for FakeTabs {
    fn list(&self) -> Vec<OpenTab> {
        self.tabs.lock().unwrap().clone()
    }

    fn set<'a>(&'a self, tabs: &'a [OpenTab], _opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        *self.set_calls.lock().unwrap() += 1;
        let failure = self.fail_set.lock().unwrap().clone();
        if let Some(e) = failure {
            return Box::pin(std::future::ready(Err(e)));
        }
        *self.tabs.lock().unwrap() = tabs
            .iter()
            .enumerate()
            .map(|(order, t)| OpenTab {
                order: order as u64,
                ..t.clone()
            })
            .collect();
        Box::pin(std::future::ready(Ok(())))
    }
}

pub(crate) fn tab(repo_path: &str, order: u64) -> OpenTab {
    OpenTab {
        repo_path: repo_path.into(),
        alias: None,
        worktree_group: None,
        order,
        kind: gitaverse_app_appstate::OpenTabKind::Repo,
        view: None,
    }
}

/// Which `GlobalGitConfig` call fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GitOp {
    Get,
    Set,
    Unset,
}

/// In-memory global git config with failure injection (TS `FakeGitConfig`).
#[derive(Default)]
pub(crate) struct FakeGitConfig {
    pub(crate) values: Mutex<BTreeMap<String, String>>,
    /// Insertion order of keys, as the TS `Map` keeps it.
    order: Mutex<Vec<String>>,
    pub(crate) log: Mutex<Vec<String>>,
    pub(crate) fail_on: Mutex<Option<(GitOp, String)>>,
}

impl FakeGitConfig {
    pub(crate) fn with(initial: &[(&str, &str)]) -> Self {
        let g = Self::default();
        for (k, v) in initial {
            g.insert(k, v);
        }
        g
    }

    fn insert(&self, key: &str, value: &str) {
        let mut order = self.order.lock().unwrap();
        if !order.iter().any(|k| k == key) {
            order.push(key.to_owned());
        }
        self.values
            .lock()
            .unwrap()
            .insert(key.to_owned(), value.to_owned());
    }

    fn remove(&self, key: &str) {
        self.order.lock().unwrap().retain(|k| k != key);
        self.values.lock().unwrap().remove(key);
    }

    pub(crate) fn value(&self, key: &str) -> Option<String> {
        self.values.lock().unwrap().get(key).cloned()
    }

    /// Entries in insertion order (`[...map]`).
    pub(crate) fn entries(&self) -> Vec<(String, String)> {
        let values = self.values.lock().unwrap();
        self.order
            .lock()
            .unwrap()
            .iter()
            .filter_map(|k| values.get(k).map(|v| (k.clone(), v.clone())))
            .collect()
    }

    pub(crate) fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    pub(crate) fn fail_on(&self, op: GitOp, key: &str) {
        *self.fail_on.lock().unwrap() = Some((op, key.to_owned()));
    }

    pub(crate) fn clear_failure(&self) {
        *self.fail_on.lock().unwrap() = None;
    }

    fn maybe_fail(&self, op: GitOp, key: &str) -> Option<AppError> {
        let f = self.fail_on.lock().unwrap();
        matches!(&*f, Some((o, k)) if *o == op && k == key)
            .then(|| AppError::new(ErrorCode::Io, Message::new("test.io", "config locked")))
    }
}

impl GlobalGitConfig for FakeGitConfig {
    fn get<'a>(
        &'a self,
        key: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<String>>> {
        let r = match self.maybe_fail(GitOp::Get, key) {
            Some(e) => Err(e),
            None => Ok(self.value(key)),
        };
        Box::pin(std::future::ready(r))
    }

    fn set<'a>(
        &'a self,
        key: &'a str,
        value: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let r = if let Some(e) = self.maybe_fail(GitOp::Set, key) {
            Err(e)
        } else {
            self.log.lock().unwrap().push(format!("set {key}"));
            self.insert(key, value);
            Ok(())
        };
        Box::pin(std::future::ready(r))
    }

    fn unset<'a>(&'a self, key: &'a str, _opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        let r = if let Some(e) = self.maybe_fail(GitOp::Unset, key) {
            Err(e)
        } else {
            self.log.lock().unwrap().push(format!("unset {key}"));
            self.remove(key);
            Ok(())
        };
        Box::pin(std::future::ready(r))
    }
}

type StatHook = Box<dyn Fn(&std::path::Path) + Send + Sync>;

/// An [`InMemoryFileSystem`] whose `stat` calls can be observed, the Rust form of the TS tests
/// that replace `fs.stat` on the instance.
pub(crate) struct HookedFs {
    pub(crate) inner: Arc<gitaverse_testing::InMemoryFileSystem>,
    before_stat: Mutex<Option<StatHook>>,
}

impl HookedFs {
    pub(crate) fn new(inner: Arc<gitaverse_testing::InMemoryFileSystem>) -> Self {
        Self {
            inner,
            before_stat: Mutex::new(None),
        }
    }

    pub(crate) fn set_before_stat(&self, hook: impl Fn(&std::path::Path) + Send + Sync + 'static) {
        *self.before_stat.lock().unwrap() = Some(Box::new(hook));
    }
}

impl gitaverse_ports::FileSystemPort for HookedFs {
    fn read_file<'a>(
        &'a self,
        path: &'a std::path::Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        self.inner.read_file(path, opts)
    }

    fn read_text<'a>(
        &'a self,
        path: &'a std::path::Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        self.inner.read_text(path, opts)
    }

    fn write_file_atomic<'a>(
        &'a self,
        path: &'a std::path::Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.write_file_atomic(path, data, opts)
    }

    fn stat<'a>(
        &'a self,
        path: &'a std::path::Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<gitaverse_ports::FileStat>>> {
        if let Some(hook) = self.before_stat.lock().unwrap().as_ref() {
            hook(path);
        }
        self.inner.stat(path, opts)
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a std::path::Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<gitaverse_ports::DirEntry>>> {
        self.inner.read_dir(path, opts)
    }

    fn mkdirp<'a>(
        &'a self,
        path: &'a std::path::Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.mkdirp(path, opts)
    }

    fn remove<'a>(
        &'a self,
        path: &'a std::path::Path,
        remove: &'a gitaverse_ports::RemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.remove(path, remove, opts)
    }

    fn realpath<'a>(
        &'a self,
        path: &'a std::path::Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<std::path::PathBuf>> {
        self.inner.realpath(path, opts)
    }

    fn rename<'a>(
        &'a self,
        from: &'a std::path::Path,
        to: &'a std::path::Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.rename(from, to, opts)
    }

    fn exists<'a>(
        &'a self,
        path: &'a std::path::Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, bool> {
        self.inner.exists(path, opts)
    }
}

/// An in-memory file system for `platform` seeded with empty `files` (TS
/// `new InMemoryFileSystem({ windows }).seed(files)`).
pub(crate) fn fs_for(
    platform: Platform,
    files: &[&str],
) -> Arc<gitaverse_testing::InMemoryFileSystem> {
    let fs = Arc::new(gitaverse_testing::InMemoryFileSystem::with_options(
        gitaverse_testing::InMemoryFileSystemOptions {
            windows: platform == Platform::Win32,
            clock: None,
        },
    ));
    fs.seed(files.iter().map(|f| (*f, "")));
    fs
}

/// A fake environment of `platform` with `vars` (TS `new FakeEnv({ platform, vars })`).
pub(crate) fn env_for(
    platform: Platform,
    vars: &[(&str, &str)],
) -> Arc<gitaverse_testing::FakeEnv> {
    Arc::new(gitaverse_testing::FakeEnv::with_options(
        gitaverse_testing::FakeEnvOptions {
            platform: Some(platform),
            vars: vars
                .iter()
                .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
                .collect(),
            ..gitaverse_testing::FakeEnvOptions::default()
        },
    ))
}
