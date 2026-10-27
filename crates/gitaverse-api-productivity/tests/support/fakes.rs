//! Fakes of the services the unit tests do not run for real (port of `__fixtures__/fakes.ts`):
//! the blame engine, the working-file service, the Launchpad and WIP services, and a registry
//! stand-in for bulk workspace actions. Each records its calls so a test sees what a method
//! handed to the service.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use gitaverse_api_productivity::{ProductivityFiles, ProductivityLaunchpad, ProductivityWip};
use gitaverse_application::session::{
    BackgroundTasks, GenerationClock, RefreshScheduler, RefreshSchedulerDeps,
    RefreshSchedulerOptions, RepoLock, RepoLockDeps, SessionCaches, SessionCachesOptions,
    SessionCore, SessionCoreInit,
};
use gitaverse_application::{
    CommandResult, ExternalChange, FetchCallOptions, FetchOutcome, FetchRequest, FileVersion,
    LaunchpadCounts, LaunchpadFilters, LaunchpadOptions, LaunchpadResult, OpenOptions,
    ReadFileOptions, RemoteFetcher, RepoSummary, RepositorySession, RunOptions, SessionProvider,
    SessionVisibility, WipOptions, WipReport, WorkingFile, WriteFileOptions, WrittenFile,
};
use gitaverse_domain::{
    EolStyle, ObjectFormat, Oid, RepoId, RepoPath, RepoRelativePath, RepositoryInfo, Revspec,
    Signature, TextEncodingName,
};
use gitaverse_kernel::{
    AppError, BoxFuture, ByteBudget, CallOptions, Result, ResultStream, StreamSummary,
};
use gitaverse_ports::{
    BlameHunk, BlameOptions, BlamePort, BlamePrevious, FetchRemotes, GitEngine, NoopDisposer,
    RefChange, RefChangeKind,
};
use gitaverse_testing::read_model::{InMemoryReadModel, ScenarioBuilder, files};
use gitaverse_testing::{FakeClock, FakeMetrics, InMemoryFileSystem};

use super::lock;

/// A 40-digit hex fixture id (TS `oid`).
pub(crate) fn oid(c: char) -> Oid {
    Oid::parse(&c.to_string().repeat(40)).expect("oid")
}

/// A signature (TS `signature`).
pub(crate) fn signature(name: &str, time: i64) -> Signature {
    Signature {
        name: name.to_owned(),
        email: format!("{}@example.test", name.to_lowercase()),
        time,
        offset_minutes: 60,
    }
}

/// A blame hunk of `lines.len()` lines at `start` (TS `hunk`).
pub(crate) fn hunk(start: u32, lines: &[&str]) -> BlameHunk {
    BlameHunk {
        oid: oid('a'),
        final_start: start,
        line_count: u32::try_from(lines.len()).expect("lines"),
        orig_start: start,
        path: RepoRelativePath::parse("a.txt").expect("path"),
        author: signature("Ada", 1_700_000_000),
        committer: signature("Bob", 1_700_000_000),
        summary: "first".to_owned(),
        previous: None,
        boundary: false,
        lines: lines.iter().map(|l| (*l).to_owned()).collect(),
    }
}

/// The previous version of a hunk.
pub(crate) fn previous(c: char, path: &str) -> BlamePrevious {
    BlamePrevious {
        oid: oid(c),
        path: RepoRelativePath::parse(path).expect("path"),
    }
}

/// One `blame` call (TS `BlameCall`).
#[derive(Clone)]
pub(crate) struct BlameCall {
    pub(crate) rev: String,
    pub(crate) path: String,
    pub(crate) opts: BlameOptions,
    pub(crate) options: CallOptions,
}

/// A scripted blame port (TS `FakeBlame`).
#[derive(Default)]
pub(crate) struct FakeBlame {
    pub(crate) calls: Mutex<Vec<BlameCall>>,
    pub(crate) hunks: Mutex<Vec<BlameHunk>>,
    pub(crate) failure: Mutex<Option<AppError>>,
}

impl BlamePort for FakeBlame {
    fn blame(
        &self,
        _repo: &RepositoryInfo,
        rev: &Revspec,
        path: &RepoRelativePath,
        blame: &BlameOptions,
        opts: &CallOptions,
    ) -> ResultStream<BlameHunk> {
        lock(&self.calls).push(BlameCall {
            rev: rev.to_string(),
            path: path.to_string(),
            opts: *blame,
            options: opts.clone(),
        });
        let hunks = lock(&self.hunks).clone();
        let failure = lock(&self.failure).clone();
        ResultStream::with_cancel(
            move |push, token| async move {
                if let Some(e) = failure {
                    return Err(e);
                }
                let mut n = 0;
                for h in hunks {
                    if token.is_cancelled() {
                        return Err(AppError::cancelled());
                    }
                    push.push(h).await;
                    n += 1;
                }
                Ok(StreamSummary {
                    count: n,
                    partial: false,
                })
            },
            &opts.cancel,
        )
    }
}

/// One call of the working-file service.
#[derive(Clone, Debug)]
pub(crate) enum FileCall {
    Read {
        path: String,
        o: ReadFileOptions,
    },
    Write {
        path: String,
        content: String,
        options: WriteFileOptions,
        run: RunOptions,
    },
    Version {
        path: String,
    },
    ChangedSince {
        path: String,
        seen: Option<FileVersion>,
    },
}

/// The default file of [`FakeFiles`].
pub(crate) fn sample_file() -> WorkingFile {
    WorkingFile {
        path: "a.txt".to_owned(),
        binary: false,
        content: "hello\r\nworld\r\n".to_owned(),
        encoding: TextEncodingName::Utf8,
        bom: false,
        eol: EolStyle::Crlf,
        lossy: false,
        symlink: false,
        version: FileVersion {
            mtime_ms: 1000.0,
            size: 14,
        },
    }
}

fn sample_written() -> WrittenFile {
    WrittenFile {
        path: "a.txt".to_owned(),
        created: false,
        changed: true,
        bytes: 14,
        staged: true,
        created_dirs: Vec::new(),
        before: Some("aaaa".to_owned()),
        after: "bbbb".to_owned(),
        index_after: Some("c".repeat(40)),
        version: FileVersion {
            mtime_ms: 2000.0,
            size: 14,
        },
    }
}

/// A scripted working-file service (TS `FakeFiles`).
pub(crate) struct FakeFiles {
    pub(crate) calls: Mutex<Vec<FileCall>>,
    pub(crate) file: Mutex<WorkingFile>,
    pub(crate) failure: Mutex<Option<AppError>>,
    pub(crate) version: Mutex<Option<FileVersion>>,
    pub(crate) change: Mutex<ExternalChange>,
}

impl Default for FakeFiles {
    fn default() -> Self {
        Self {
            calls: Mutex::default(),
            file: Mutex::new(sample_file()),
            failure: Mutex::default(),
            version: Mutex::new(Some(FileVersion {
                mtime_ms: 1000.0,
                size: 14,
            })),
            change: Mutex::new(ExternalChange::Unchanged),
        }
    }
}

impl FakeFiles {
    fn fail(&self) -> Result<()> {
        lock(&self.failure).clone().map_or(Ok(()), Err)
    }

    pub(crate) fn calls(&self) -> Vec<FileCall> {
        lock(&self.calls).clone()
    }
}

impl ProductivityFiles for FakeFiles {
    fn read<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        path: &'a str,
        o: &'a ReadFileOptions,
    ) -> BoxFuture<'a, Result<WorkingFile>> {
        lock(&self.calls).push(FileCall::Read {
            path: path.to_owned(),
            o: o.clone(),
        });
        let r = self.fail().map(|()| lock(&self.file).clone());
        Box::pin(std::future::ready(r))
    }

    fn write<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        path: &'a str,
        content: &'a str,
        options: &'a WriteFileOptions,
        o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<WrittenFile>>> {
        lock(&self.calls).push(FileCall::Write {
            path: path.to_owned(),
            content: content.to_owned(),
            options: options.clone(),
            run: o.clone(),
        });
        let r = self.fail().map(|()| CommandResult {
            op_id: "op-1".to_owned(),
            value: sample_written(),
            warnings: Vec::new(),
            journal_entry_id: Some("j1".to_owned()),
        });
        Box::pin(std::future::ready(r))
    }

    fn version<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        path: &'a str,
        _o: &'a ReadFileOptions,
    ) -> BoxFuture<'a, Result<Option<FileVersion>>> {
        lock(&self.calls).push(FileCall::Version {
            path: path.to_owned(),
        });
        let r = self.fail().map(|()| *lock(&self.version));
        Box::pin(std::future::ready(r))
    }

    fn changed_since<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        path: &'a str,
        seen: Option<&'a FileVersion>,
        _o: &'a ReadFileOptions,
    ) -> BoxFuture<'a, Result<ExternalChange>> {
        lock(&self.calls).push(FileCall::ChangedSince {
            path: path.to_owned(),
            seen: seen.copied(),
        });
        let r = self.fail().map(|()| *lock(&self.change));
        Box::pin(std::future::ready(r))
    }
}

/// One `items` call (TS `LaunchpadCall`).
#[derive(Clone, Debug)]
pub(crate) struct LaunchpadCall {
    pub(crate) workspace_id: String,
    pub(crate) filters: LaunchpadFilters,
    pub(crate) options: LaunchpadOptions,
}

/// A scripted Launchpad service (TS `FakeLaunchpad`).
pub(crate) struct FakeLaunchpad {
    pub(crate) calls: Mutex<Vec<LaunchpadCall>>,
    pub(crate) result: Mutex<LaunchpadResult>,
    pub(crate) failure: Mutex<Option<AppError>>,
}

impl Default for FakeLaunchpad {
    fn default() -> Self {
        Self {
            calls: Mutex::default(),
            result: Mutex::new(LaunchpadResult {
                items: Vec::new(),
                skipped: Vec::new(),
                failures: Vec::new(),
                counts: LaunchpadCounts::default(),
                truncated: false,
            }),
            failure: Mutex::default(),
        }
    }
}

impl ProductivityLaunchpad for FakeLaunchpad {
    fn items<'a>(
        &'a self,
        workspace_id: &'a str,
        filters: &'a LaunchpadFilters,
        lo: &'a LaunchpadOptions,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<LaunchpadResult>> {
        lock(&self.calls).push(LaunchpadCall {
            workspace_id: workspace_id.to_owned(),
            filters: filters.clone(),
            options: *lo,
        });
        let r = match lock(&self.failure).clone() {
            Some(e) => Err(e),
            None => Ok(lock(&self.result).clone()),
        };
        Box::pin(std::future::ready(r))
    }
}

/// A scripted WIP service (TS `FakeWip`).
pub(crate) struct FakeWip {
    pub(crate) calls: Mutex<Vec<(String, WipOptions)>>,
    pub(crate) report: Mutex<WipReport>,
    pub(crate) failure: Mutex<Option<AppError>>,
}

impl Default for FakeWip {
    fn default() -> Self {
        Self {
            calls: Mutex::default(),
            report: Mutex::new(WipReport {
                repos: Vec::new(),
                skipped: Vec::new(),
                failures: Vec::new(),
                examined: 0,
            }),
            failure: Mutex::default(),
        }
    }
}

impl ProductivityWip for FakeWip {
    fn repos<'a>(
        &'a self,
        workspace_id: &'a str,
        w: &'a WipOptions,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WipReport>> {
        lock(&self.calls).push((workspace_id.to_owned(), w.clone()));
        let r = match lock(&self.failure).clone() {
            Some(e) => Err(e),
            None => Ok(lock(&self.report).clone()),
        };
        Box::pin(std::future::ready(r))
    }
}

/// A real session nobody registered, over an in-memory engine (the TS structural session fake:
/// `id`, `path`, `visibility`, `info.isBare`). The id is `s:<path>`.
pub(crate) fn fake_session(path: &str, visibility: SessionVisibility) -> Arc<RepositorySession> {
    let git_dir = format!("{path}/.git");
    let info = RepositoryInfo {
        id: RepoId::parse(&format!("s:{path}")).expect("id"),
        worktree: Some(RepoPath::parse(path).expect("path")),
        git_dir: RepoPath::parse(&git_dir).expect("git dir"),
        common_dir: RepoPath::parse(&git_dir).expect("common dir"),
        is_bare: false,
        is_shallow: false,
        object_format: ObjectFormat::Sha1,
    };
    let clock = FakeClock::new();
    let model = InMemoryReadModel::new(
        &ScenarioBuilder::new()
            .commit("a", files(&[("a.txt", "a\n")]))
            .build(),
    );
    let engine = GitEngine::new(model.engine(), Arc::new(NoopDisposer));
    let generations = Arc::new(GenerationClock::new());
    let budget = ByteBudget::new(1_000_000);
    let caches = Arc::new(SessionCaches::new(
        Arc::clone(&generations),
        &budget.reserve("s", 1),
        SessionCachesOptions::default(),
    ));
    let lock = Arc::new(RepoLock::new(RepoLockDeps {
        clock: Arc::new(clock.clone()),
        metrics: Arc::new(FakeMetrics::new()),
    }));
    let core = SessionCore::new(SessionCoreInit {
        id: info.id.clone(),
        info,
        engine,
        lock,
        caches,
        generations,
        visibility,
    });
    let refresh = RefreshScheduler::new(
        core.clone(),
        RefreshSchedulerDeps {
            clock: Arc::new(clock),
            fs: Arc::new(InMemoryFileSystem::new()),
            tasks: BackgroundTasks::new(),
        },
        &RefreshSchedulerOptions::default(),
    );
    Arc::new(RepositorySession::unregistered(core, refresh))
}

#[derive(Default)]
struct SessionsState {
    open: Vec<(String, Arc<RepositorySession>)>,
    opened: Vec<String>,
    closed: Vec<String>,
    fail_open: HashMap<String, AppError>,
}

/// A fake registry for bulk workspace actions: opens fake sessions, records opens and closes
/// (TS `FakeSessions`).
#[derive(Default)]
pub(crate) struct FakeSessions {
    state: Mutex<SessionsState>,
}

impl FakeSessions {
    pub(crate) fn closed(&self) -> Vec<String> {
        lock(&self.state).closed.clone()
    }

    pub(crate) fn fail_open(&self, path: &str, error: AppError) {
        lock(&self.state).fail_open.insert(path.to_owned(), error);
    }
}

impl SessionProvider for FakeSessions {
    fn open<'a>(
        &'a self,
        path: &'a Path,
        open: OpenOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Arc<RepositorySession>>> {
        let path = path.to_string_lossy().into_owned();
        let r = {
            let mut s = lock(&self.state);
            if let Some(e) = s.fail_open.get(&path) {
                Err(e.clone())
            } else {
                s.opened.push(path.clone());
                if let Some((_, session)) = s.open.iter().find(|(p, _)| *p == path) {
                    Ok(Arc::clone(session))
                } else {
                    let session =
                        fake_session(&path, open.visibility.unwrap_or(SessionVisibility::Visible));
                    s.open.push((path, Arc::clone(&session)));
                    Ok(session)
                }
            }
        };
        Box::pin(std::future::ready(r))
    }

    fn close<'a>(&'a self, id: &'a RepoId, _opts: &'a CallOptions) -> BoxFuture<'a, ()> {
        let mut s = lock(&self.state);
        s.closed.push(id.as_str().to_owned());
        s.open.retain(|(_, session)| session.id != *id);
        Box::pin(std::future::ready(()))
    }

    fn list(&self) -> Vec<RepoSummary> {
        lock(&self.state)
            .open
            .iter()
            .map(|(path, s)| RepoSummary {
                id: s.id.clone(),
                path: path.clone(),
                git_dir: format!("{path}/.git"),
                common_dir: format!("{path}/.git"),
                worktree_group: format!("{path}/.git"),
                is_bare: false,
                is_linked_worktree: false,
                visibility: s.visibility(),
                watching: false,
            })
            .collect()
    }
}

/// The bulk fetch of the unit rig: records the sessions it fetched, fails the ones in
/// `fail`, and reports two ref changes otherwise.
#[derive(Default)]
pub(crate) struct FakeFetch {
    pub(crate) log: Mutex<Vec<String>>,
    pub(crate) fail: Mutex<HashMap<String, AppError>>,
}

fn change() -> RefChange {
    RefChange {
        ref_name: "refs/remotes/origin/main".to_owned(),
        kind: RefChangeKind::Updated,
        from: Some(oid('a')),
        to: Some(oid('b')),
    }
}

impl RemoteFetcher for FakeFetch {
    fn fetch<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        _req: &'a FetchRequest,
        _o: &'a FetchCallOptions,
    ) -> BoxFuture<'a, Result<FetchOutcome>> {
        let id = session.id.as_str().to_owned();
        lock(&self.log).push(id.clone());
        let r = match lock(&self.fail).get(&id) {
            Some(e) => Err(e.clone()),
            None => Ok(FetchOutcome {
                remotes: FetchRemotes::All,
                updates: vec![change(), change()],
                journal_entry_id: None,
                warnings: Vec::new(),
            }),
        };
        Box::pin(std::future::ready(r))
    }
}
