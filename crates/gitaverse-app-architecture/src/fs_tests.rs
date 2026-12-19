//! File systems for the unit tests. [`Probe`]: an [`InMemoryFileSystem`] that records the
//! folders and files read, fails `read_dir` or `read_file` for chosen paths, and can cancel a
//! token when a chosen folder is listed. [`Jittery`]: an [`InMemoryFileSystem`] whose stats,
//! reads and listings give way a pseudo-random number of times before they answer, so the calls
//! in flight finish in a shuffled order; it records every call as it is made and counts the
//! calls in flight: the stats and reads of files that exist and every listing (a scan's stats
//! of folders and of missing paths, such as the root and the saved file, run outside its slots
//! and are not counted).

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use futures_lite::future::yield_now;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Result,
};
use gitaverse_ports::{DirEntry, FileStat, FileSystemPort, RemoveOptions};
use gitaverse_testing::InMemoryFileSystem;

/// See the module documentation.
#[derive(Default)]
pub(crate) struct Probe {
    pub(crate) inner: InMemoryFileSystem,
    pub(crate) unreadable: Mutex<Vec<PathBuf>>,
    pub(crate) cancel_on: Mutex<Option<(PathBuf, CancellationToken)>>,
    pub(crate) reads: Mutex<Vec<PathBuf>>,
}

impl Probe {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// A probe over `inner` (for example a file system whose times come from a clock).
    pub(crate) fn over(inner: InMemoryFileSystem) -> Arc<Self> {
        Arc::new(Self {
            inner,
            ..Self::default()
        })
    }

    /// `read_dir` and `read_file` of `path` fail with `Io`.
    pub(crate) fn unreadable(&self, path: &str) {
        self.unreadable
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(PathBuf::from(path));
    }

    /// Listing `path` cancels `token`.
    pub(crate) fn cancel_on(&self, path: &str, token: CancellationToken) {
        *self
            .cancel_on
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((PathBuf::from(path), token));
    }

    /// Every folder listed and file read, in order.
    pub(crate) fn reads(&self) -> Vec<PathBuf> {
        self.reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn touch(&self, path: &Path) -> Result<()> {
        self.reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(path.to_path_buf());
        if self
            .unreadable
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|p| p == path)
        {
            return Err(AppError::new(
                ErrorCode::Io,
                Message::new("testing.probe.denied", "Permission denied."),
            ));
        }
        Ok(())
    }
}

impl FileSystemPort for Probe {
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        if let Err(e) = self.touch(path) {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.read_file(path, opts)
    }

    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        if let Err(e) = self.touch(path) {
            return Box::pin(std::future::ready(Err(e)));
        }
        self.inner.read_text(path, opts)
    }

    fn write_file_atomic<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.write_file_atomic(path, data, opts)
    }

    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<FileStat>>> {
        self.inner.stat(path, opts)
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>>> {
        if let Err(e) = self.touch(path) {
            return Box::pin(std::future::ready(Err(e)));
        }
        let listed = self.inner.read_dir(path, opts);
        let cancel = self
            .cancel_on
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Box::pin(async move {
            let out = listed.await;
            if let Some((at, token)) = cancel
                && at == path
            {
                token.cancel();
            }
            out
        })
    }

    fn mkdirp<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        self.inner.mkdirp(path, opts)
    }

    fn remove<'a>(
        &'a self,
        path: &'a Path,
        remove: &'a RemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.remove(path, remove, opts)
    }

    fn realpath<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        self.inner.realpath(path, opts)
    }

    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.rename(from, to, opts)
    }

    fn exists<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, bool> {
        self.inner.exists(path, opts)
    }
}

/// `fs` as the port the scan's functions take.
pub(crate) fn port<F: FileSystemPort + 'static>(fs: &Arc<F>) -> Arc<dyn FileSystemPort> {
    Arc::clone(fs) as Arc<dyn FileSystemPort>
}

/// A call of [`Jittery`] that gives way before it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Call {
    /// `stat`.
    Stat,
    /// `read_file`.
    Read,
    /// `read_dir`.
    List,
}

/// What [`Jittery`] records and is told.
#[derive(Default)]
struct Jitter {
    /// Every call, in the order made.
    calls: Vec<(Call, PathBuf)>,
    /// The calls in flight, per kind.
    in_flight: HashMap<Call, usize>,
    /// The most calls in flight at once, per kind.
    most: HashMap<Call, usize>,
    /// The most stats and listings in flight at once, together.
    most_meta: usize,
    /// Failures queued per call and path.
    faults: HashMap<(Call, PathBuf), VecDeque<AppError>>,
    /// Sizes `stat` reports whatever the content.
    stat_sizes: HashMap<PathBuf, u64>,
    /// The token cancelled when the n-th read (from 1) is made.
    cancel_on_read: Option<(usize, CancellationToken)>,
    /// How many calls were made (the state of the pseudo-random waits).
    made: u64,
}

/// See the module documentation. Each call gives way 0 to `most_yields` times, from `seed`.
pub(crate) struct Jittery {
    pub(crate) inner: InMemoryFileSystem,
    seed: u64,
    most_yields: u64,
    state: Mutex<Jitter>,
}

/// One step of the `SplitMix64` generator: a well-mixed number from `x`.
fn mix(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// A call in flight: it ends when dropped, finished or abandoned. `counted` is false for a call
/// the counts leave out.
struct Flight<'a> {
    fs: &'a Jittery,
    call: Call,
    counted: bool,
}

impl Drop for Flight<'_> {
    fn drop(&mut self) {
        if !self.counted {
            return;
        }
        let mut state = self.fs.lock();
        if let Some(n) = state.in_flight.get_mut(&self.call) {
            *n = n.saturating_sub(1);
        }
    }
}

/// Gives way `n` times.
async fn give_way(n: u64) {
    for _ in 0..n {
        yield_now().await;
    }
}

/// An `Io` failure, retryable or not.
pub(crate) fn io_error(retryable: bool) -> AppError {
    AppError::new(
        ErrorCode::Io,
        Message::new("testing.jittery.io", "The call failed."),
    )
    .retryable(retryable)
}

impl Jittery {
    /// An empty file system whose calls give way 0 to 20 times, from `seed`.
    pub(crate) fn new(seed: u64) -> Arc<Self> {
        Self::with_yields(seed, 20)
    }

    /// An empty file system whose calls give way 0 to `most_yields` times, from `seed`.
    pub(crate) fn with_yields(seed: u64, most_yields: u64) -> Arc<Self> {
        Arc::new(Self {
            inner: InMemoryFileSystem::new(),
            seed,
            most_yields,
            state: Mutex::default(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Jitter> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next `call` of `path` fails with `error` (queued: several calls fail in order).
    pub(crate) fn fail(&self, call: Call, path: &str, error: AppError) {
        self.lock()
            .faults
            .entry((call, PathBuf::from(path)))
            .or_default()
            .push_back(error);
    }

    /// `stat` of `path` reports `size`, whatever its content.
    pub(crate) fn stat_size(&self, path: &str, size: u64) {
        self.lock().stat_sizes.insert(PathBuf::from(path), size);
    }

    /// Making the `n`-th read (from 1) cancels `token`.
    pub(crate) fn cancel_on_read(&self, n: usize, token: CancellationToken) {
        self.lock().cancel_on_read = Some((n, token));
    }

    /// Every call made, in order.
    pub(crate) fn calls(&self) -> Vec<(Call, PathBuf)> {
        self.lock().calls.clone()
    }

    /// The paths of the calls of `call` made, in order.
    pub(crate) fn paths(&self, call: Call) -> Vec<PathBuf> {
        self.lock()
            .calls
            .iter()
            .filter(|(c, _)| *c == call)
            .map(|(_, p)| p.clone())
            .collect()
    }

    /// The most calls of `call` that were in flight at once.
    pub(crate) fn most(&self, call: Call) -> usize {
        self.lock().most.get(&call).copied().unwrap_or(0)
    }

    /// The most stats and listings that were in flight at once, together.
    pub(crate) fn most_meta(&self) -> usize {
        self.lock().most_meta
    }

    /// Records `call` of `path` as it is made: answers how many times it gives way, the failure
    /// queued for it, and the call in flight.
    fn begin(&self, call: Call, path: &Path) -> (u64, Option<AppError>, Flight<'_>) {
        let counted = call == Call::List || self.inner.peek(&path.to_string_lossy()).is_some();
        let (yields, fault, cancel) = {
            let mut state = self.lock();
            state.made += 1;
            let yields = mix(self.seed ^ state.made.wrapping_mul(0xA24B_AED4_963E_E407))
                % (self.most_yields + 1);
            state.calls.push((call, path.to_path_buf()));
            if counted {
                let n = {
                    let n = state.in_flight.entry(call).or_default();
                    *n += 1;
                    *n
                };
                let most = state.most.entry(call).or_default();
                *most = (*most).max(n);
                let meta = state.in_flight.get(&Call::Stat).copied().unwrap_or(0)
                    + state.in_flight.get(&Call::List).copied().unwrap_or(0);
                state.most_meta = state.most_meta.max(meta);
            }
            let fault = state
                .faults
                .get_mut(&(call, path.to_path_buf()))
                .and_then(VecDeque::pop_front);
            let reads = state.calls.iter().filter(|(c, _)| *c == Call::Read).count();
            let cancel = match &state.cancel_on_read {
                Some((at, token)) if call == Call::Read && *at == reads => Some(token.clone()),
                _ => None,
            };
            (yields, fault, cancel)
        };
        if let Some(token) = cancel {
            token.cancel();
        }
        (
            yields,
            fault,
            Flight {
                fs: self,
                call,
                counted,
            },
        )
    }
}

impl FileSystemPort for Jittery {
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        let (yields, fault, flight) = self.begin(Call::Read, path);
        Box::pin(async move {
            let _flight = flight;
            give_way(yields).await;
            if let Some(e) = fault {
                return Err(e);
            }
            self.inner.read_file(path, opts).await
        })
    }

    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        self.inner.read_text(path, opts)
    }

    fn write_file_atomic<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.write_file_atomic(path, data, opts)
    }

    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<FileStat>>> {
        let (yields, fault, flight) = self.begin(Call::Stat, path);
        Box::pin(async move {
            let _flight = flight;
            give_way(yields).await;
            if let Some(e) = fault {
                return Err(e);
            }
            let stat = self.inner.stat(path, opts).await?;
            let size = self.lock().stat_sizes.get(path).copied();
            Ok(stat.map(|s| FileStat {
                size: size.unwrap_or(s.size),
                ..s
            }))
        })
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>>> {
        let (yields, fault, flight) = self.begin(Call::List, path);
        Box::pin(async move {
            let _flight = flight;
            give_way(yields).await;
            if let Some(e) = fault {
                return Err(e);
            }
            self.inner.read_dir(path, opts).await
        })
    }

    fn mkdirp<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        self.inner.mkdirp(path, opts)
    }

    fn remove<'a>(
        &'a self,
        path: &'a Path,
        remove: &'a RemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.remove(path, remove, opts)
    }

    fn realpath<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        self.inner.realpath(path, opts)
    }

    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.rename(from, to, opts)
    }

    fn exists<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, bool> {
        self.inner.exists(path, opts)
    }
}

/// What [`Gated`] records.
#[derive(Default)]
struct Gates {
    /// The paths whose reads wait for [`Gated::open`]; `None`: every read waits.
    closed: Option<Vec<PathBuf>>,
    /// Every read made, in order.
    reads: Vec<PathBuf>,
    /// The reads in flight, and the most at once.
    in_flight: usize,
    most: usize,
}

/// An [`InMemoryFileSystem`] whose reads of chosen paths (or of every path) wait until the test
/// opens the gate, as a download from a cloud drive waits: the read stays in flight, on its
/// thread, until it ends, whoever stopped waiting for it. It records the reads made and counts
/// those in flight.
pub(crate) struct Gated {
    pub(crate) inner: InMemoryFileSystem,
    state: Mutex<Gates>,
    gate: async_lock::Semaphore,
}

/// A read of [`Gated`] in flight, counted until it ends or is dropped.
struct GatedFlight<'a>(&'a Gated);

impl Drop for GatedFlight<'_> {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.in_flight = state.in_flight.saturating_sub(1);
    }
}

impl Gated {
    /// Reads of `paths` wait for the gate; the others answer at once.
    pub(crate) fn closed_for(paths: &[&str]) -> Arc<Self> {
        Arc::new(Self {
            inner: InMemoryFileSystem::new(),
            state: Mutex::new(Gates {
                closed: Some(paths.iter().map(PathBuf::from).collect()),
                ..Gates::default()
            }),
            gate: async_lock::Semaphore::new(0),
        })
    }

    /// Every read waits for the gate.
    pub(crate) fn all_closed() -> Arc<Self> {
        Arc::new(Self {
            inner: InMemoryFileSystem::new(),
            state: Mutex::new(Gates::default()),
            gate: async_lock::Semaphore::new(0),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Gates> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lets every read waiting now, and every later one, through.
    pub(crate) fn open(&self) {
        self.gate.add_permits(1 << 40);
    }

    /// Every read made, in order.
    pub(crate) fn reads(&self) -> Vec<PathBuf> {
        self.lock().reads.clone()
    }

    /// The reads in flight now.
    pub(crate) fn in_flight(&self) -> usize {
        self.lock().in_flight
    }

    /// The most reads that were in flight at once.
    pub(crate) fn most(&self) -> usize {
        self.lock().most
    }
}

impl FileSystemPort for Gated {
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        let waits = {
            let mut state = self.lock();
            state.reads.push(path.to_path_buf());
            state.in_flight += 1;
            state.most = state.most.max(state.in_flight);
            state
                .closed
                .as_ref()
                .is_none_or(|closed| closed.iter().any(|p| p == path))
        };
        let flight = GatedFlight(self);
        Box::pin(async move {
            let _flight = flight;
            if waits {
                // The gate's permits are never given back: one opening per read.
                self.gate.acquire().await.forget();
            }
            self.inner.read_file(path, opts).await
        })
    }

    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        self.inner.read_text(path, opts)
    }

    fn write_file_atomic<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.write_file_atomic(path, data, opts)
    }

    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<FileStat>>> {
        self.inner.stat(path, opts)
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>>> {
        self.inner.read_dir(path, opts)
    }

    fn mkdirp<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        self.inner.mkdirp(path, opts)
    }

    fn remove<'a>(
        &'a self,
        path: &'a Path,
        remove: &'a RemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.remove(path, remove, opts)
    }

    fn realpath<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        self.inner.realpath(path, opts)
    }

    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.rename(from, to, opts)
    }

    fn exists<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, bool> {
        self.inner.exists(path, opts)
    }
}
