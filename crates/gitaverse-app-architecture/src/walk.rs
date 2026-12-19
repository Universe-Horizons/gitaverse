//! The working-folder tree source: a breadth-first walk over [`FileSystemPort::read_dir`], the
//! stats of the files `plan` chose and their reading, within the budgets of design.md §6.1.
//!
//! The walk never enters a folder that `gitaverse_arch_detect::skip_dir` names, one that holds a
//! [`CACHE_TAG`] file, or one git ignores; it neither follows nor reads a symbolic link; it skips
//! an entry that disappears while it runs. Unreadable folders and files are skipped and counted
//! in a [`Cut`]. `.env` files are reduced to their names before anything else sees them.
//!
//! The walk lists up to [`LIST_AHEAD`] folders ahead, in breadth-first order; every planned file
//! is stat-ed ([`stat_planned`]), then read ([`read`]). All three run several calls at once,
//! because a folder or a file that lives only in a cloud drive costs a round trip or a download,
//! and those run in parallel; but every decision (enter, skip, count, keep) is made in queue or
//! plan order, exactly as making one call at a time would make it, so the tree, the files kept,
//! the cuts and the progress are the same. Each scan starts its calls in that order, one permit
//! of the service's [`Slots`] at a time ([`READ_SLOTS`], [`META_SLOTS`]), so the calls in
//! flight are bounded across every scan and the scans share the permits; a call that Stop
//! abandons keeps its permit until it ends.

use std::collections::{BTreeSet, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use futures_lite::future::{or, poll_fn, ready};
use gitaverse_arch_detect::{CACHE_TAG, ReadPlan, env_names_only, skip_dir};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Result};
use gitaverse_ports::{DirEntry, FileKind, FileStat, FileSystemPort};

use crate::ahead::Ahead;
use crate::model::{Cut, FileRole, SourceFile, TreeEntry, Wanted};
use crate::paths::is_binary;
use crate::records::{Phase, Progress};
use crate::slots::{Acquire, Permit, Slots};

/// The most directories a walk enters.
pub(crate) const MAX_DIRS: u64 = 20_000;

/// The most files a walk lists.
pub(crate) const MAX_FILES: u64 = 200_000;

/// How often (in files) the walk and the reading report their progress.
pub(crate) const PROGRESS_EVERY: u32 = 50;

/// The limit of the cut of the folders the walk could not list.
pub(crate) const LIMIT_UNREADABLE_DIRS: &str = "unreadable directories";

/// The limit of the cut of the files that could not be stat-ed or read.
pub(crate) const LIMIT_UNREADABLE_FILES: &str = "unreadable files";

/// The most planned files the service reads at once: every scan and every quick summary
/// together, through the service's `read_slots`. A file whose content lives only in a cloud
/// drive is downloaded by its first read; measured on such files, reading 1, 8, 32 and 64 at a
/// time took 840, 140, 49 and 45 ms per file, so the gain stops near 32. Each read in flight
/// holds a thread of the shared blocking pool and a file descriptor for the whole download, also
/// after Stop (the [`Slots`] keep its permit until it ends).
pub(crate) const READ_SLOTS: usize = 32;

/// The most stats of planned files and listings of the walk in flight at once, every scan and
/// summary together, through the service's `meta_slots`. Without it, five discoveries at once
/// could hold about 400 threads of the blocking pool and about 100 file descriptors, under
/// macOS's default soft limit of 256; with it and [`READ_SLOTS`], architecture has at most 64
/// calls of the file system in flight in all, each holding a thread and at most one descriptor,
/// however often Stop and Refresh come.
pub(crate) const META_SLOTS: usize = 32;

/// How many planned files one scan reads ahead of the file it decides on. A slow read (a large
/// download) at the front must not stop the reads behind it, so the window is wide and
/// [`AHEAD_BYTES`] is what bounds it in practice; the reads in flight are bounded by the slots.
pub(crate) const READ_AHEAD: usize = 4_096;

/// How many bytes (by their stat sizes) one scan reads ahead of the file it decides on. A file
/// larger than this still starts when nothing else is ahead.
pub(crate) const AHEAD_BYTES: u64 = 16 * 1024 * 1024;

/// How many stats of planned files one scan keeps queued.
pub(crate) const STAT_AHEAD: usize = 1_024;

/// How many folders one walk lists ahead of the folder it takes in: a slow listing at the front
/// must not stop the listings behind it; the listings in flight are bounded by the slots.
pub(crate) const LIST_AHEAD: usize = 256;

/// The budgets of a walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limits {
    /// The most directories entered.
    pub(crate) max_dirs: u64,
    /// The most files listed.
    pub(crate) max_files: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_dirs: MAX_DIRS,
            max_files: MAX_FILES,
        }
    }
}

/// What a walk found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Walked {
    /// Every file, repository-relative, sorted by path (sizes unknown: the reading stats).
    pub(crate) tree: Vec<TreeEntry>,
    /// The walk's own cuts.
    pub(crate) cuts: Vec<Cut>,
}

/// A cut of `limit` saying `detail`.
pub(crate) fn cut(limit: &str, detail: String) -> Cut {
    Cut {
        limit: Arc::from(limit),
        detail: Arc::from(detail),
    }
}

/// "1 file" or "3 files".
fn count(n: u64, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

fn to_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn child(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        name.to_owned()
    } else {
        format!("{rel}/{name}")
    }
}

/// The call that lists the folder `dir`.
fn list_call(
    fs: &Arc<dyn FileSystemPort>,
    dir: &Path,
) -> impl FnOnce(CallOptions) -> BoxFuture<'static, Result<Vec<DirEntry>>> + Send + 'static {
    let fs = Arc::clone(fs);
    let dir = dir.to_path_buf();
    move |opts| Box::pin(async move { fs.read_dir(&dir, &opts).await })
}

/// The listing of the folder `dir`, once a permit of `meta` is held ([`guarded`]).
fn list_one<'a>(
    fs: &Arc<dyn FileSystemPort>,
    dir: &Path,
    meta: &'a Slots,
    opts: &'a CallOptions,
) -> BoxFuture<'a, Result<Vec<DirEntry>>> {
    Box::pin(guarded(meta, opts, list_call(fs, dir)))
}

/// Lists the files below `root` (see the module documentation). `ignored` holds the
/// root-relative folders git ignores, without a trailing `/`.
///
/// The walk is breadth first, from a queue of folders. Up to [`LIST_AHEAD`] folders at the
/// front of the queue are listed ahead, one permit of `meta` at a time and while the walk waits
/// for the front, but only those that will be entered (the folder at position `p` is entered
/// when the folders entered so far plus `p` stay under `limits.max_dirs`, as every folder taken
/// in before it counts until the limit); the listings are taken in queue order, so the folders
/// entered, the cuts and the progress are those of listing one folder at a time. A listing that
/// fails with a transient error is made once more at its turn.
///
/// # Errors
///
/// `Cancelled` (checked per directory); the file system's errors for the root itself.
pub(crate) async fn walk(
    fs: &Arc<dyn FileSystemPort>,
    root: &Path,
    ignored: &BTreeSet<String>,
    limits: Limits,
    meta: &Slots,
    progress: &(dyn Fn(Progress) + Send + Sync),
    opts: &CallOptions,
) -> Result<Walked> {
    let mut out = Walked::default();
    let mut queue: VecDeque<(PathBuf, String)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), String::new()));
    let (mut dirs, mut dirs_left, mut files_left, mut unreadable) = (0_u64, 0_u64, 0_u64, 0_u64);
    let mut reported = 0_usize;
    // The listings started for the first `started` folders of the queue, in queue order, and
    // the permit asked for the next one.
    let mut ahead: Ahead<'_, Result<Vec<DirEntry>>> = Ahead::new();
    let mut started = 0_usize;
    let mut asking: Option<Acquire> = None;
    let mut stop = std::pin::pin!(opts.cancel.cancelled());
    progress(Progress {
        phase: Phase::Listing,
        files: 0,
    });
    while !queue.is_empty() {
        opts.cancel.check()?;
        let listed = next_or_stop(&mut ahead, stop.as_mut(), |ahead, cx| {
            while started < LIST_AHEAD
                && dirs.saturating_add(u64::try_from(started).unwrap_or(u64::MAX)) < limits.max_dirs
                && !opts.cancel.is_cancelled()
                && let Some((dir, _)) = queue.get(started)
            {
                let Poll::Ready(permit) = poll_permit(&mut asking, meta, cx) else {
                    return Poll::Pending;
                };
                ahead.push(Box::pin(held(meta, permit, opts, list_call(fs, dir))));
                started += 1;
            }
            asking = None;
            Poll::Ready(())
        })
        .await?;
        let Some((dir, rel)) = queue.pop_front() else {
            break;
        };
        // A folder whose listing started is always entered (see above); one whose listing did
        // not start is past the limit (or Stop came).
        if listed.is_some() {
            started -= 1;
        }
        if dirs >= limits.max_dirs {
            dirs_left += 1;
            continue;
        }
        dirs += 1;
        let listing = if let Some(listing) = listed {
            listing
        } else {
            asking = None;
            ahead.beside(list_one(fs, &dir, meta, opts)).await
        };
        let listing = match listing {
            Err(e) if transient(&e) => {
                // A permit asked for and not taken is given back first, so the slots hand it on.
                asking = None;
                ahead.beside(list_one(fs, &dir, meta, opts)).await
            }
            listing => listing,
        };
        let entries = match listing {
            Ok(entries) => entries,
            Err(e) if rel.is_empty() => return Err(e),
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            // It disappeared while the walk ran.
            Err(e) if e.code() == ErrorCode::NotFound => continue,
            Err(e) => {
                tracing::debug!(path = %rel, code = %e.code(), "architecture: a folder cannot be read");
                unreadable += 1;
                continue;
            }
        };
        let mut entries: Vec<(String, FileKind)> = entries
            .into_iter()
            .filter_map(|e| e.name.into_string().ok().map(|name| (name, e.kind)))
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let tagged = entries
            .iter()
            .any(|(name, kind)| name == CACHE_TAG && *kind == FileKind::File);
        if tagged && !rel.is_empty() {
            continue;
        }
        for (name, kind) in entries {
            match kind {
                FileKind::Directory => {
                    let path = child(&rel, &name);
                    if !skip_dir(&name) && !ignored.contains(&path) {
                        queue.push_back((dir.join(&name), path));
                    }
                }
                FileKind::File => {
                    if u64::try_from(out.tree.len()).unwrap_or(u64::MAX) >= limits.max_files {
                        files_left += 1;
                        continue;
                    }
                    out.tree.push(TreeEntry {
                        path: Arc::from(child(&rel, &name)),
                        size: None,
                    });
                }
                // A symbolic link is neither followed nor read; sockets and devices are no files.
                FileKind::Symlink | FileKind::Other => {}
            }
        }
        if out.tree.len() >= reported + PROGRESS_EVERY as usize {
            reported = out.tree.len();
            progress(Progress {
                phase: Phase::Listing,
                files: to_u32(reported),
            });
        }
    }
    out.tree.sort();
    progress(Progress {
        phase: Phase::Listing,
        files: to_u32(out.tree.len()),
    });
    if dirs_left > 0 {
        out.cuts.push(cut(
            "directories",
            format!(
                "{} directories is the limit ({} left out)",
                limits.max_dirs,
                count(dirs_left, "was", "were")
            ),
        ));
    }
    if files_left > 0 {
        out.cuts.push(cut(
            "files listed",
            format!(
                "{} files is the limit ({} left out)",
                limits.max_files,
                count(files_left, "file was", "files were")
            ),
        ));
    }
    if unreadable > 0 {
        out.cuts.push(cut(
            LIMIT_UNREADABLE_DIRS,
            format!(
                "{} could not be read",
                count(unreadable, "directory", "directories")
            ),
        ));
    }
    Ok(out)
}

/// What the reading found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Read {
    /// The texts, `.env` files reduced to names.
    pub(crate) files: Vec<SourceFile>,
    /// What was not read, and why.
    pub(crate) cuts: Vec<Cut>,
    /// A file that the stat found was gone when it was read: the folder changed while it was
    /// read.
    pub(crate) vanished: bool,
}

/// What the reading of either tree source counts as it goes, and the cuts it adds: the files
/// over their size limit, those beyond the bytes in all, binary files and files that could not
/// be read. The working folder and a commit share it, so both say the same thing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    /// Files over their `max_bytes`.
    pub(crate) too_long: u64,
    /// Binary files.
    pub(crate) binary: u64,
    /// Files that could not be read.
    pub(crate) unreadable: u64,
    /// Files beyond the bytes in all.
    pub(crate) over_total: u64,
    /// The bytes kept so far.
    pub(crate) total: u64,
}

impl Tally {
    /// True (and counted) when a file of `size` bytes does not fit in `max_total_bytes`, or an
    /// earlier one did not: the files after a cut are left out too, as `plan` does.
    pub(crate) fn over(&mut self, size: u64, max_total_bytes: u64) -> bool {
        if self.over_total > 0 || self.total.saturating_add(size) > max_total_bytes {
            self.over_total += 1;
            return true;
        }
        false
    }

    /// Keeps `bytes` as the text of `w` in `out` unless they are binary (counted): decoded
    /// lossily, and passed through [`env_names_only`] for a file of role
    /// [`FileRole::EnvNames`] before it is stored. Answers whether it was kept.
    pub(crate) fn keep(&mut self, w: &Wanted, bytes: &[u8], out: &mut Vec<SourceFile>) -> bool {
        if is_binary(bytes) {
            self.binary += 1;
            return false;
        }
        self.total = self
            .total
            .saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        let text = String::from_utf8_lossy(bytes);
        let text = if w.role == FileRole::EnvNames {
            env_names_only(&text)
        } else {
            text.into_owned()
        };
        out.push(SourceFile {
            path: Arc::clone(&w.path),
            role: w.role,
            text: Arc::from(text),
        });
        true
    }

    /// The cuts of what was counted.
    pub(crate) fn cuts(&self, max_total_bytes: u64) -> Vec<Cut> {
        let mut cuts = Vec::new();
        if self.too_long > 0 {
            cuts.push(cut(
                "bytes per file",
                format!(
                    "{} over the size limit",
                    count(self.too_long, "file was", "files were")
                ),
            ));
        }
        if self.over_total > 0 {
            cuts.push(cut(
                "bytes in all",
                format!(
                    "{max_total_bytes} bytes is the limit ({} left out)",
                    count(self.over_total, "file was", "files were")
                ),
            ));
        }
        if self.binary > 0 {
            cuts.push(cut(
                "binary files",
                format!(
                    "{} binary and not read",
                    count(self.binary, "file was", "files were")
                ),
            ));
        }
        if self.unreadable > 0 {
            cuts.push(cut(
                LIMIT_UNREADABLE_FILES,
                format!(
                    "{} could not be read",
                    count(self.unreadable, "file", "files")
                ),
            ));
        }
        cuts
    }
}

/// Reports the files read every [`PROGRESS_EVERY`] files (`read` files are kept so far).
pub(crate) fn report_reading(read: usize, progress: &(dyn Fn(Progress) + Send + Sync)) {
    if read.is_multiple_of(PROGRESS_EVERY as usize) {
        progress(Progress {
            phase: Phase::Reading,
            files: to_u32(read),
        });
    }
}

/// Reports the files read when the reading ends.
pub(crate) fn report_read(read: usize, progress: &(dyn Fn(Progress) + Send + Sync)) {
    progress(Progress {
        phase: Phase::Reading,
        files: to_u32(read),
    });
}

/// The native path of the repository-relative `rel` below `root`.
fn native(root: &Path, rel: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    path.extend(rel.split('/'));
    path
}

/// True for an error worth one more attempt: `Io` marked retryable (the OS adapter's own retries
/// of `EBUSY`, `EAGAIN`, `EMFILE` or `ENFILE` ran out), which reading many files at once can
/// cause.
fn transient(e: &AppError) -> bool {
    e.code() == ErrorCode::Io && e.is_retryable()
}

/// Polls the permit asked for in `asking`, asking `slots` for one first when none is; the
/// permit, once it comes, leaves `asking` empty.
fn poll_permit(asking: &mut Option<Acquire>, slots: &Slots, cx: &mut Context<'_>) -> Poll<Permit> {
    let acquire = asking.get_or_insert_with(|| slots.acquire());
    let permit = std::task::ready!(Pin::new(acquire).poll(cx));
    *asking = None;
    Poll::Ready(permit)
}

/// [`Ahead::next_filling`] raced against `stop` (the scan's [`CancellationToken::cancelled`]):
/// the token's reason as soon as Stop comes, also while the fill waits for a permit, which no
/// call in flight would answer for.
async fn next_or_stop<'a, T, S>(
    ahead: &mut Ahead<'a, T>,
    mut stop: Pin<&mut S>,
    fill: impl FnMut(&mut Ahead<'a, T>, &mut Context<'_>) -> Poll<()>,
) -> Result<Option<T>>
where
    S: Future<Output = AppError>,
{
    let mut next = std::pin::pin!(ahead.next_filling(fill));
    poll_fn(|cx| {
        if let Poll::Ready(reason) = stop.as_mut().poll(cx) {
            return Poll::Ready(Err(reason));
        }
        next.as_mut().poll(cx).map(Ok)
    })
    .await
}

/// A call of the file system made under a permit of `slots`, until it ends: dropped before
/// that (Stop, or its scan dropped), it gives the call to `slots`, which keep it with its
/// permit until it ends ([`Slots::keep`]).
struct Kept<'s, T: Send + 'static> {
    slots: &'s Slots,
    work: Option<BoxFuture<'static, Result<T>>>,
}

impl<T: Send + 'static> Drop for Kept<'_, T> {
    fn drop(&mut self) {
        if let Some(work) = self.work.take() {
            self.slots.keep(Box::pin(async move {
                let _ = work.await;
            }));
        }
    }
}

/// Makes `call` holding `permit`, once `opts` is checked again, raced against `opts.cancel`:
/// no call starts after Stop, and a call cut short by Stop answers the token's reason at once.
/// The call itself is made with options of its own, which nothing cancels, so it ends only when
/// the file system's call ends; cut short, by Stop or because this future is dropped, it goes to
/// `slots` with its permit, which it frees then ([`Kept`]): the thread and the descriptor it
/// holds stay counted.
async fn held<T, F>(slots: &Slots, permit: Permit, opts: &CallOptions, call: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce(CallOptions) -> BoxFuture<'static, Result<T>> + Send,
{
    opts.cancel.check()?;
    let own = CallOptions {
        cancel: CancellationToken::new(),
        ..opts.clone()
    };
    let call = call(own);
    let mut kept = Kept {
        slots,
        work: Some(Box::pin(async move {
            let out = call.await;
            drop(permit);
            out
        })),
    };
    let mut cancelled = std::pin::pin!(opts.cancel.cancelled());
    poll_fn(|cx| {
        if let Some(work) = kept.work.as_mut()
            && let Poll::Ready(out) = work.as_mut().poll(cx)
        {
            // It ended: nothing is left to keep.
            kept.work = None;
            return Poll::Ready(out);
        }
        cancelled.as_mut().poll(cx).map(Err)
    })
    .await
}

/// Makes `call` once a permit of `slots` is held (asked for in line, raced against
/// `opts.cancel`), as [`held`] makes it: for the calls a scan makes out of order (another
/// attempt at a file whose turn has come).
async fn guarded<T, F>(slots: &Slots, opts: &CallOptions, call: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce(CallOptions) -> BoxFuture<'static, Result<T>> + Send,
{
    opts.cancel.check()?;
    let cancelled = opts.cancel.cancelled();
    let permit = or(async { Ok(slots.acquire().await) }, async move {
        Err(cancelled.await)
    })
    .await?;
    held(slots, permit, opts, call).await
}

/// What the stat of a planned file found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Seen {
    /// There is nothing at its path (or a dangling link).
    Missing,
    /// It could not be stat-ed.
    Unreadable,
    /// Its kind, size, modification time, permissions and inode.
    Found(FileStat),
}

/// The call that stats the planned file `w` below `root`.
fn stat_call(
    fs: &Arc<dyn FileSystemPort>,
    root: &Path,
    w: &Wanted,
) -> impl FnOnce(CallOptions) -> BoxFuture<'static, Result<Option<FileStat>>> + Send + 'static {
    let fs = Arc::clone(fs);
    let path = native(root, &w.path);
    move |opts| Box::pin(async move { fs.stat(&path, &opts).await })
}

/// Stats every file of `plan` below `root`, up to [`STAT_AHEAD`] queued, each started in plan
/// order within a permit of `meta`, and answers what each stat found, in plan order. A stat that
/// fails with a transient error is made once more at its turn; any other error makes the file
/// [`Seen::Unreadable`]. Nothing is read.
///
/// # Errors
///
/// `Cancelled` (checked before each stat starts and each answer is taken).
pub(crate) async fn stat_planned(
    fs: &Arc<dyn FileSystemPort>,
    root: &Path,
    plan: &ReadPlan,
    meta: &Slots,
    opts: &CallOptions,
) -> Result<Vec<Seen>> {
    let wanted = &plan.wanted;
    let mut out: Vec<Seen> = Vec::with_capacity(wanted.len());
    let mut ahead: Ahead<'_, Result<Option<FileStat>>> = Ahead::new();
    let mut started = 0_usize;
    let mut asking: Option<Acquire> = None;
    let mut stop = std::pin::pin!(opts.cancel.cancelled());
    while out.len() < wanted.len() {
        opts.cancel.check()?;
        let answer = next_or_stop(&mut ahead, stop.as_mut(), |ahead, cx| {
            while ahead.len() < STAT_AHEAD
                && !opts.cancel.is_cancelled()
                && let Some(w) = wanted.get(started)
            {
                let Poll::Ready(permit) = poll_permit(&mut asking, meta, cx) else {
                    return Poll::Pending;
                };
                ahead.push(Box::pin(held(meta, permit, opts, stat_call(fs, root, w))));
                started += 1;
            }
            asking = None;
            Poll::Ready(())
        })
        .await?;
        // Only Stop leaves the front's stat unstarted.
        let Some(answer) = answer else {
            opts.cancel.check()?;
            break;
        };
        opts.cancel.check()?;
        let answer = match (answer, wanted.get(out.len())) {
            (Err(e), Some(w)) if transient(&e) => {
                asking = None;
                ahead
                    .beside(guarded(meta, opts, stat_call(fs, root, w)))
                    .await
            }
            (answer, _) => answer,
        };
        out.push(match answer {
            Ok(Some(stat)) => Seen::Found(stat),
            Ok(None) => Seen::Missing,
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            Err(_) => Seen::Unreadable,
        });
    }
    Ok(out)
}

/// The bytes a read of a planned file whose stat found `seen` would bring, by its stat, when it
/// is to be read at all: `None` for a file that is skipped or counted without a read (missing,
/// unreadable, not a file, or over its `max_bytes`).
fn to_read(seen: Seen, max_bytes: u64) -> Option<u64> {
    match seen {
        Seen::Found(stat) if stat.kind == FileKind::File && stat.size <= max_bytes => {
            Some(stat.size)
        }
        Seen::Missing | Seen::Unreadable | Seen::Found(_) => None,
    }
}

/// The call that reads the planned file `w` below `root`. A file longer than its `max_bytes` (it
/// grew after its stat) is cut there, into a buffer of its own, so a read in flight never holds
/// more than one file's limit.
fn read_call(
    fs: &Arc<dyn FileSystemPort>,
    root: &Path,
    w: &Wanted,
) -> impl FnOnce(CallOptions) -> BoxFuture<'static, Result<Vec<u8>>> + Send + 'static {
    let fs = Arc::clone(fs);
    let path = native(root, &w.path);
    let max = usize::try_from(w.max_bytes).unwrap_or(usize::MAX);
    move |opts| {
        Box::pin(async move {
            let mut bytes = fs.read_file(&path, &opts).await?;
            if bytes.len() > max {
                bytes = bytes.get(..max).unwrap_or_default().to_vec();
            }
            Ok(bytes)
        })
    }
}

/// Reads the files of `plan` below `root`, deciding on each in plan order from what
/// [`stat_planned`] found (`seen`, in plan order), exactly as reading one file at a time would:
/// a missing file and something that is not a file are skipped, a file that could not be
/// stat-ed or read is skipped and counted, a file larger than its `max_bytes` is counted and
/// skipped, binary content (a NUL byte in the first 8 KiB) is counted and skipped, the rest is
/// decoded lossily, and a file of role [`FileRole::EnvNames`] passes through
/// [`env_names_only`] before it is stored. A file that disappeared is skipped (and
/// [`Read::vanished`] says so). The bytes in all stay within `max_total_bytes`: once a file does
/// not fit, the rest are left out.
///
/// The reads run ahead of the decisions, up to [`READ_AHEAD`] files and [`AHEAD_BYTES`] bytes,
/// started in plan order, one permit of `slots` at a time, also while the scan waits for the
/// file it decides on: a slow read at the front leaves the other permits busy. A read starts only
/// for a file the bytes in all leave room for, counting every read started and not yet decided
/// at its stat size, so none starts for a file the cut leaves out (unless an earlier file grew
/// after its stat). A read that fails with a transient error is made once more at its turn.
///
/// # Errors
///
/// `Cancelled` (checked before each read starts and each decision).
#[expect(
    clippy::too_many_arguments,
    reason = "the inputs of the walk and of the stats, what the stats found and the shared slots"
)]
pub(crate) async fn read(
    fs: &Arc<dyn FileSystemPort>,
    root: &Path,
    plan: &ReadPlan,
    seen: &[Seen],
    slots: &Slots,
    max_total_bytes: u64,
    progress: &(dyn Fn(Progress) + Send + Sync),
    opts: &CallOptions,
) -> Result<Read> {
    let wanted = &plan.wanted;
    let seen_at = |i: usize| seen.get(i).copied().unwrap_or(Seen::Missing);
    let mut out = Read::default();
    let mut tally = Tally::default();
    let mut ahead: Ahead<'_, Option<Result<Vec<u8>>>> = Ahead::new();
    // The next planned file to consider starting, the stat sizes of the reads started and not
    // yet decided, and the permit asked for the next read.
    let mut next = 0_usize;
    let mut ahead_bytes = 0_u64;
    let mut asking: Option<Acquire> = None;
    let mut stop = std::pin::pin!(opts.cancel.cancelled());
    for (i, w) in wanted.iter().enumerate() {
        opts.cancel.check()?;
        // Start the reads ahead while the answer for file `i` is awaited. A file that needs no
        // read is queued as answered; one that might not fit in the bytes in all waits until
        // the files before it are decided. When nothing is started before file `i`, nothing
        // before it is undecided, so the test is the one `Tally::over` makes: such a file is
        // certainly left out, without a read.
        let fetched = next_or_stop(&mut ahead, stop.as_mut(), |ahead, cx| {
            while next < i.saturating_add(READ_AHEAD)
                && tally.over_total == 0
                && !opts.cancel.is_cancelled()
                && let Some(ahead_of) = wanted.get(next)
            {
                let Some(size) = to_read(seen_at(next), ahead_of.max_bytes) else {
                    ahead.push(Box::pin(ready(None)));
                    next += 1;
                    continue;
                };
                if tally.total.saturating_add(ahead_bytes).saturating_add(size) > max_total_bytes
                    || (ahead_bytes > 0 && ahead_bytes.saturating_add(size) > AHEAD_BYTES)
                {
                    break;
                }
                let Poll::Ready(permit) = poll_permit(&mut asking, slots, cx) else {
                    return Poll::Pending;
                };
                let reading = held(slots, permit, opts, read_call(fs, root, ahead_of));
                ahead.push(Box::pin(async move { Some(reading.await) }));
                ahead_bytes = ahead_bytes.saturating_add(size);
                next += 1;
            }
            asking = None;
            Poll::Ready(())
        })
        .await?;
        let fetched = if let Some(fetched) = fetched {
            if let Some(size) = to_read(seen_at(i), w.max_bytes) {
                ahead_bytes = ahead_bytes.saturating_sub(size);
            }
            fetched
        } else {
            next = i + 1;
            None
        };

        // The decisions of a read of one file at a time, in plan order.
        let stat = match seen_at(i) {
            Seen::Missing => continue,
            Seen::Unreadable => {
                tally.unreadable += 1;
                continue;
            }
            Seen::Found(stat) => stat,
        };
        if stat.kind != FileKind::File {
            continue;
        }
        if stat.size > w.max_bytes {
            tally.too_long += 1;
            continue;
        }
        if tally.over(stat.size, max_total_bytes) {
            continue;
        }
        let answer = if let Some(answer) = fetched {
            answer
        } else {
            // Not started: nothing is ahead of it (see above), so it is read now.
            asking = None;
            ahead
                .beside(guarded(slots, opts, read_call(fs, root, w)))
                .await
        };
        let answer = match answer {
            Err(e) if transient(&e) => {
                asking = None;
                ahead
                    .beside(guarded(slots, opts, read_call(fs, root, w)))
                    .await
            }
            answer => answer,
        };
        let bytes = match answer {
            Ok(bytes) => bytes,
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            Err(e) if e.code() == ErrorCode::NotFound => {
                out.vanished = true;
                continue;
            }
            Err(e) => {
                tracing::debug!(path = %w.path, code = %e.code(), "architecture: a file cannot be read");
                tally.unreadable += 1;
                continue;
            }
        };
        if tally.keep(w, &bytes, &mut out.files) {
            report_reading(out.files.len(), progress);
        }
    }
    report_read(out.files.len(), progress);
    out.cuts = tally.cuts(max_total_bytes);
    Ok(out)
}

#[cfg(test)]
#[path = "walk_tests.rs"]
mod tests;
