//! Test helpers shared with sibling engine crates' tests (feature `test-support`; port of the
//! git-exec-level parts of `write/__fixtures__/fake-stack.ts` and `contract-support.ts`).
//!
//! Only helpers built on this crate's own dependencies live here; fakes come from
//! `gitaverse-testing` and fixture repositories from `gitaverse-git-fixtures`, which each test
//! crate adds as dev-dependencies.

// Test helpers report a broken test setup by panicking with a clear message, like an
// assertion (as in gitaverse-test-support).
#![allow(
    clippy::panic,
    clippy::expect_used,
    clippy::missing_panics_doc,
    reason = "test-only helpers panic like assertions"
)]

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use gitaverse_domain::{ObjectFormat, Oid, RepoId, RepoPath, RepositoryInfo};
use gitaverse_kernel::{AppError, BoxFuture, Result};
use gitaverse_ports::Platform;

use crate::PoolRegistry;

/// The fixed argv prefix of every built command.
pub const ARGV_PREFIX: [&str; 7] = [
    "--no-pager",
    "-c",
    "core.quotepath=false",
    "-c",
    "color.ui=never",
    "-c",
    "i18n.logOutputEncoding=UTF-8",
];

/// `args` without [`ARGV_PREFIX`]; panics when the prefix is missing.
pub fn strip_argv_prefix(args: &[String]) -> Vec<String> {
    let head: Vec<&str> = args
        .iter()
        .take(ARGV_PREFIX.len())
        .map(String::as_str)
        .collect();
    assert!(
        head == ARGV_PREFIX,
        "unexpected argv prefix {}",
        head.join(" ")
    );
    args.iter().skip(ARGV_PREFIX.len()).cloned().collect()
}

/// A 40-hex object id made of the character `c` (`sha('a')` is `aaaa…`).
pub fn sha(c: char) -> Oid {
    Oid::parse(&c.to_string().repeat(40)).expect("a hex character")
}

/// `sha('a')`.
pub fn oid_a() -> Oid {
    sha('a')
}

/// `sha('b')`.
pub fn oid_b() -> Oid {
    sha('b')
}

/// `sha('c')`.
pub fn oid_c() -> Oid {
    sha('c')
}

/// The repository of the fake stacks: `/work/my repo` (or `C:\work\my repo` on Windows), id
/// `repo-1`, SHA-1, optionally bare.
pub fn fake_repo(platform: Platform, bare: bool) -> RepositoryInfo {
    let win = platform == Platform::Win32;
    let root = if win {
        "C:\\work\\my repo"
    } else {
        "/work/my repo"
    };
    let sep = if win { '\\' } else { '/' };
    let git_dir = if bare {
        root.to_owned()
    } else {
        format!("{root}{sep}.git")
    };
    let path = |s: &str| RepoPath::parse(s).expect("an absolute path");
    RepositoryInfo {
        id: RepoId::parse("repo-1").expect("a repository id"),
        worktree: (!bare).then(|| path(root)),
        git_dir: path(&git_dir),
        common_dir: path(&git_dir),
        is_bare: bare,
        is_shallow: false,
        object_format: ObjectFormat::Sha1,
    }
}

/// The `RepositoryInfo` of a fixture repository (TS `infoOf`), from its parts: `worktree` is
/// `None` for a bare repository.
pub fn repo_info(
    id: &str,
    worktree: Option<&Path>,
    git_dir: &Path,
    common_dir: &Path,
    object_format: ObjectFormat,
) -> RepositoryInfo {
    let path = |p: &Path| RepoPath::parse(&p.to_string_lossy()).expect("an absolute path");
    RepositoryInfo {
        id: RepoId::parse(id).expect("a repository id"),
        worktree: worktree.map(path),
        git_dir: path(git_dir),
        common_dir: path(common_dir),
        is_bare: worktree.is_none(),
        is_shallow: false,
        object_format,
    }
}

/// Unwraps an `Ok` or fails the test with the error's code, message and details.
pub fn unwrap<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| {
        panic!(
            "expected Ok, got Err {:?}: {} {:?}",
            e.code(),
            e.message().fallback,
            e.details()
        )
    })
}

type Hook = Box<dyn Fn(&RepositoryInfo) + Send + Sync>;

/// Records disposal calls in order (and in an event log the test may share with a spawner
/// matcher); can fail or run a hook before recording.
#[derive(Clone, Default)]
pub struct FakePools {
    inner: Arc<Inner>,
}

#[derive(Default)]
struct Inner {
    disposed: Mutex<Vec<String>>,
    log: Arc<Mutex<Vec<String>>>,
    fail: Mutex<Option<AppError>>,
    hook: Mutex<Option<Hook>>,
}

impl std::fmt::Debug for FakePools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakePools")
            .field("disposed", &self.disposed())
            .finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl FakePools {
    /// A registry with its own event log.
    pub fn new() -> Self {
        Self::default()
    }

    /// A registry writing `dispose:<repo id>` to `log`.
    pub fn with_log(log: Arc<Mutex<Vec<String>>>) -> Self {
        Self {
            inner: Arc::new(Inner {
                log,
                ..Inner::default()
            }),
        }
    }

    /// Repository ids disposed so far, in order.
    pub fn disposed(&self) -> Vec<String> {
        lock(&self.inner.disposed).clone()
    }

    /// The shared event log.
    pub fn log(&self) -> Arc<Mutex<Vec<String>>> {
        Arc::clone(&self.inner.log)
    }

    /// Makes every later disposal fail with `error` (TS: a rejecting `disposeFor`).
    pub fn fail_with(&self, error: AppError) {
        *lock(&self.inner.fail) = Some(error);
    }

    /// Runs `hook` at the start of every later disposal.
    pub fn before_dispose(&self, hook: impl Fn(&RepositoryInfo) + Send + Sync + 'static) {
        *lock(&self.inner.hook) = Some(Box::new(hook));
    }
}

impl PoolRegistry for FakePools {
    fn dispose_for<'a>(&'a self, repo: &'a RepositoryInfo) -> BoxFuture<'a, Result<()>> {
        if let Some(hook) = lock(&self.inner.hook).as_ref() {
            hook(repo);
        }
        let failure = lock(&self.inner.fail).clone();
        let result = if let Some(e) = failure {
            Err(e)
        } else {
            lock(&self.inner.disposed).push(repo.id.as_str().to_owned());
            lock(&self.inner.log).push(format!("dispose:{}", repo.id));
            Ok(())
        };
        Box::pin(std::future::ready(result))
    }
}
