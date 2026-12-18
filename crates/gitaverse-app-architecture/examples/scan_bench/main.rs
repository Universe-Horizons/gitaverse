//! Times the Architecture scan of a folder on slow storage, per phase:
//! `cargo run -p gitaverse-app-architecture --example scan_bench -- [options]`.
//!
//! The scan is `ArchitectureService::discover` over the OS file system, wrapped so that the first
//! read of each file waits a fixed time, as a file whose content lives only in a cloud drive
//! does the first time it is read (its stat stays fast); the first listing of each folder can
//! wait too. Every call of the file system is recorded and the scan's progress events mark its
//! phases, so the command prints, for each run: the walk (folders listed), the plan, the stats
//! and the reads of the planned files (wall time, and the time spent inside the calls), detection
//! and assembly, the saved file, and the cache writes; the files read and listed, the most reads
//! in flight at once, and digests of the model and of the progress events (a change that keeps
//! the results keeps both). Each run ends with one `scan-bench {...}` JSON line.
//!
//! Run it on a local folder: on a folder in a cloud drive it downloads what it reads.
//!
//! Options:
//!
//! - `--root <folder>`: the folder to scan (default: this repository's working folder).
//! - `--synthetic <folder>`: writes a synthetic folder of projects there first (the folder must
//!   not exist) and scans it: `--projects <n>` repositories (default 40), each with a build
//!   folder its `.gitignore` names, and an Xcode build folder `DerivedData-gestures` of
//!   `--derived-files <n>` files (default 7,289) at the top. The folder is not a repository.
//! - `--repo`: copies the folder's files (by the walk's rules) into a new repository in a
//!   temporary folder and scans that as an open repository, with its ignore rules; then times
//!   the baseline (the model of HEAD, `discover_at`) with an empty cache, and again.
//! - `--latency-ms <n>`: the wait of a first read (default 20).
//! - `--dir-latency-ms <n>`: the wait of a first listing (default 0).
//! - `--slots <n>`: at most n waits at once, a cloud provider's own limit (default: no limit).
//! - `--runs <n>`: scans one after another in one process (default 2); a file read in an earlier
//!   run is fast unless `--evict` makes every file slow again before each run.
//! - `--stop-after-ms <n>`: stops the first run after n ms and prints how long Stop took.
//! - `--replay <n,n,…>`: after the runs, reads the files the first run read once more through a
//!   fresh slow file system, with n reads in flight, and prints the time for each n.
//! - `--summaries`: times the quick summaries of the repositories directly below the folder, as
//!   the folder home asks for them (`--runs` times).
//! - `--dump <folder>`: writes each run's model there (`run-<n>.json`), to compare two builds
//!   whose digests differ.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "a command-line benchmark: it reads the clock, blocks a thread to stand for a \
              download, copies files with std::fs and reports on the terminal"
)]

mod slow;
mod synthetic;
mod timed;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use gitaverse_adapter_os::{JsonFileDocumentStore, OsFileSystem, SystemClock};
use gitaverse_app_analysis::{
    AnalysisSettings, AnalysisSettingsSource, BlockingPool, RepoResolver, sha256_hex,
};
use gitaverse_app_architecture::{
    ArchSettingsSource, ArchitectureDeps, ArchitectureService, Discovered, Phase, Progress,
};
use gitaverse_application_testing::{RealGitEngineOptions, real_git_engine_factory};
use gitaverse_change_map::LayerMap;
use gitaverse_domain::{RepoId, RepositoryInfo};
use gitaverse_git_fixtures::IsolatedGitEnv;
use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, Result as CoreResult};
use gitaverse_ports::{DocumentStorePort, FileSystemPort, GitEngine, SecureRandomPort};
use serde_json::json;

use crate::slow::{Call, Op, SlowFs, Slowness};
use crate::timed::{Blobs, Counted, Documents};

// ------------------------------------------------------------------ arguments

struct Args {
    root: Option<PathBuf>,
    synthetic: Option<PathBuf>,
    projects: usize,
    derived_files: usize,
    repo: bool,
    slowness: Slowness,
    runs: u32,
    evict: bool,
    stop_after: Option<Duration>,
    replay: Vec<usize>,
    summaries: bool,
    dump: Option<PathBuf>,
}

const USAGE: &str = "usage: scan_bench [--root <folder> | --synthetic <new folder> [--projects n] \
[--derived-files n]] [--repo] [--latency-ms n] [--dir-latency-ms n] [--slots n] [--runs n] \
[--evict] [--stop-after-ms n] [--replay n,n,...] [--summaries] [--dump <folder>]";

fn number<T: std::str::FromStr>(value: Option<String>, name: &str) -> Result<T, String> {
    value
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| format!("{name} needs a number"))
}

fn args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let mut a = Args {
        root: None,
        synthetic: None,
        projects: 40,
        derived_files: 7_289,
        repo: false,
        slowness: Slowness {
            read: Duration::from_millis(20),
            list: Duration::ZERO,
            slots: None,
        },
        runs: 2,
        evict: false,
        stop_after: None,
        replay: Vec::new(),
        summaries: false,
        dump: None,
    };
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--root" => a.root = Some(PathBuf::from(it.next().ok_or("--root needs a folder")?)),
            "--synthetic" => {
                a.synthetic = Some(PathBuf::from(
                    it.next().ok_or("--synthetic needs a folder")?,
                ));
            }
            "--projects" => a.projects = number(it.next(), "--projects")?,
            "--derived-files" => a.derived_files = number(it.next(), "--derived-files")?,
            "--repo" => a.repo = true,
            "--latency-ms" => {
                a.slowness.read = Duration::from_millis(number(it.next(), "--latency-ms")?);
            }
            "--dir-latency-ms" => {
                a.slowness.list = Duration::from_millis(number(it.next(), "--dir-latency-ms")?);
            }
            "--slots" => a.slowness.slots = Some(number(it.next(), "--slots")?),
            "--runs" => a.runs = number(it.next(), "--runs")?,
            "--evict" => a.evict = true,
            "--stop-after-ms" => {
                a.stop_after = Some(Duration::from_millis(number(it.next(), "--stop-after-ms")?));
            }
            "--replay" => {
                let list = it.next().ok_or("--replay needs a list such as 1,8,32")?;
                a.replay = list
                    .split(',')
                    .map(|n| n.trim().parse().map_err(|_| format!("--replay: {n}")))
                    .collect::<Result<_, _>>()?;
            }
            "--summaries" => a.summaries = true,
            "--dump" => a.dump = Some(PathBuf::from(it.next().ok_or("--dump needs a folder")?)),
            other => return Err(format!("unknown option {other}\n{USAGE}")),
        }
    }
    if a.root.is_some() && a.synthetic.is_some() {
        return Err(format!(
            "--root and --synthetic exclude each other\n{USAGE}"
        ));
    }
    Ok(a)
}

// ------------------------------------------------------------------ the service's other ports

/// The open repository of `--repo`, when there is one.
struct Repos(Option<(RepositoryInfo, GitEngine)>);

impl RepoResolver for Repos {
    fn resolve(&self, id: &RepoId) -> Option<(RepositoryInfo, GitEngine)> {
        self.0
            .as_ref()
            .filter(|(info, _)| &info.id == id)
            .map(|(info, engine)| (info.clone(), engine.clone()))
    }
}

/// No layer rules: the built-in ones apply.
struct NoLayers;

impl ArchSettingsSource for NoLayers {
    fn layers(&self, _root: &str) -> Option<LayerMap> {
        None
    }
}

/// The default analysis settings (flows are not used).
struct DefaultAnalysis;

impl AnalysisSettingsSource for DefaultAnalysis {
    fn read(&self, _repo_path: &str) -> AnalysisSettings {
        AnalysisSettings::default()
    }
}

/// Fixed random bytes (flows are not used).
struct ZeroRandom;

impl SecureRandomPort for ZeroRandom {
    fn bytes(&self, length: usize) -> CoreResult<Vec<u8>> {
        Ok(vec![0; length])
    }
}

/// Discovery on the blocking pool, as the host runs it.
struct Unblock;

impl BlockingPool for Unblock {
    fn run(&self, job: Box<dyn FnOnce() + Send + 'static>) -> BoxFuture<'static, ()> {
        Box::pin(smol::unblock(job))
    }
}

// ------------------------------------------------------------------ the folder

/// This repository's working folder (the default root).
fn workspace_root() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::canonicalize(&here).unwrap_or(here)
}

/// Copies the files of `from` that the walk would list (no folder `skip_dir` names, no symbolic
/// link) into `to`; answers how many. No entry named `.git` is copied, whatever its kind: the
/// `.git` file of a linked worktree or a submodule names the git folder of the repository it
/// belongs to, and git run in the copy would then write into that repository.
fn copy_walkable(from: &Path, to: &Path) -> Result<usize, String> {
    let mut copied = 0;
    let mut dirs = vec![(from.to_path_buf(), to.to_path_buf())];
    while let Some((src, dst)) = dirs.pop() {
        std::fs::create_dir_all(&dst).map_err(|e| format!("{}: {e}", dst.display()))?;
        let entries = std::fs::read_dir(&src).map_err(|e| format!("{}: {e}", src.display()))?;
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name();
            if name == ".git" {
                continue;
            }
            let target = dst.join(&name);
            if kind.is_dir() {
                if !gitaverse_arch_detect::skip_dir(&name.to_string_lossy()) {
                    dirs.push((entry.path(), target));
                }
            } else if kind.is_file() {
                std::fs::copy(entry.path(), &target)
                    .map_err(|e| format!("{}: {e}", target.display()))?;
                copied += 1;
            }
        }
    }
    Ok(copied)
}

/// Makes `copy` a new repository of its own and commits every file in it. Git runs there only
/// once the copy's own git folder is the one git uses, so nothing is ever written into another
/// repository.
fn commit_copy(env: &IsolatedGitEnv, copy: &Path) -> Result<(), String> {
    let git_dir = copy.join(".git");
    if std::fs::symlink_metadata(&git_dir).is_ok() {
        return Err(format!("{} exists before git init", git_dir.display()));
    }
    let git = |args: &[&str]| -> Result<String, String> {
        let run = env.run(copy, args);
        if run.code == 0 {
            Ok(run.stdout_text())
        } else {
            Err(format!("git {}: {}", args.join(" "), run.stderr))
        }
    };
    git(&["init", "-q"])?;
    let own = std::fs::canonicalize(&git_dir).map_err(|e| format!("{}: {e}", git_dir.display()))?;
    let used = git(&["rev-parse", "--absolute-git-dir"])?;
    let is_dir = std::fs::symlink_metadata(&git_dir).is_ok_and(|m| m.is_dir());
    if !is_dir || Path::new(used.trim()) != own {
        return Err(format!(
            "git in {} uses {used}, not its own git folder: nothing was committed",
            copy.display()
        ));
    }
    git(&["add", "-A"])?;
    git(&["commit", "-q", "-m", "Snapshot"])?;
    Ok(())
}

/// The repositories directly below `root` (a folder holding `.git`), sorted.
fn child_repositories(root: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(root)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.join(".git").exists())
                .map(|p| p.to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

// ------------------------------------------------------------------ phases

/// The calls of one kind in a phase: how many, how many waited, and the time inside them.
#[derive(Debug, Clone, Copy, Default)]
struct Calls {
    count: usize,
    slow: usize,
    busy: Duration,
}

impl Calls {
    fn of<'a>(calls: impl Iterator<Item = &'a Call>) -> Self {
        calls.fold(Self::default(), |mut acc, c| {
            acc.count += 1;
            acc.slow += usize::from(c.slow);
            acc.busy += c.end.saturating_sub(c.start);
            acc
        })
    }
}

/// One run, split into its phases by the progress events: the walk ends with the last
/// `Listing` event, the reading ends with the `Assembling` event, the plan is the time from the
/// walk's end to the first call after it, detection and assembly the time from `Assembling` to
/// the first call after it (the saved file's checks), and the saved file the rest.
#[derive(Debug, Clone, Default)]
struct Phases {
    total: Duration,
    walk: Duration,
    lists: Calls,
    walk_other: Calls,
    plan: Duration,
    reading: Duration,
    stats: Calls,
    reads: Calls,
    detect: Duration,
    saved: Duration,
    saved_calls: Calls,
    files_kept: u32,
    reached_assembly: bool,
}

/// The phases of a run that started at `start` and ended at `end` (on the file system's clock),
/// from its `events` and `calls`.
fn phases(
    start: Duration,
    end: Duration,
    events: &[(Duration, Progress)],
    calls: &[Call],
) -> Phases {
    let listed_at = events
        .iter()
        .rev()
        .find(|(_, p)| p.phase == Phase::Listing)
        .map_or(start, |(t, _)| *t);
    let assembling_at = events
        .iter()
        .find(|(_, p)| p.phase == Phase::Assembling)
        .map(|(t, _)| *t);
    let files_kept = events
        .iter()
        .rev()
        .find(|(_, p)| p.phase == Phase::Reading)
        .map_or(0, |(_, p)| p.files);
    let first_after = |t: Duration| calls.iter().map(|c| c.start).filter(|s| *s >= t).min();
    let in_walk = |c: &&Call| c.start < listed_at;
    let read_end = assembling_at.unwrap_or(end);
    let in_reading = |c: &&Call| c.start >= listed_at && c.start < read_end;
    let plan_end = first_after(listed_at)
        .filter(|t| *t < read_end)
        .unwrap_or(read_end);
    let (detect, saved) = match assembling_at {
        Some(at) => {
            let detected = first_after(at).unwrap_or(end).min(end);
            (detected.saturating_sub(at), end.saturating_sub(detected))
        }
        None => (Duration::ZERO, Duration::ZERO),
    };
    Phases {
        total: end.saturating_sub(start),
        walk: listed_at.saturating_sub(start),
        lists: Calls::of(calls.iter().filter(in_walk).filter(|c| c.op == Op::List)),
        walk_other: Calls::of(calls.iter().filter(in_walk).filter(|c| c.op != Op::List)),
        plan: plan_end.saturating_sub(listed_at),
        reading: read_end.saturating_sub(plan_end),
        stats: Calls::of(calls.iter().filter(in_reading).filter(|c| c.op == Op::Stat)),
        reads: Calls::of(calls.iter().filter(in_reading).filter(|c| c.op == Op::Read)),
        detect,
        saved,
        saved_calls: Calls::of(
            calls
                .iter()
                .filter(|c| assembling_at.is_some_and(|at| c.start >= at)),
        ),
        files_kept,
        reached_assembly: assembling_at.is_some(),
    }
}

/// What a run did under a folder whose name starts with `DerivedData` (an Xcode build folder).
#[derive(Debug, Clone, Copy, Default)]
struct Derived {
    lists: usize,
    reads: usize,
    mentions: usize,
}

impl Derived {
    fn of(root: &Path, calls: &[Call], model: &str) -> Self {
        let under = |c: &&Call| {
            c.path.strip_prefix(root).is_ok_and(|rel| {
                rel.components()
                    .any(|p| p.as_os_str().to_string_lossy().starts_with("DerivedData"))
            })
        };
        Self {
            lists: calls
                .iter()
                .filter(under)
                .filter(|c| c.op == Op::List)
                .count(),
            reads: calls
                .iter()
                .filter(under)
                .filter(|c| c.op == Op::Read)
                .count(),
            mentions: model.matches("DerivedData").count(),
        }
    }
}

/// `1.234 s` or `56.7 ms`.
fn secs(d: Duration) -> String {
    if d >= Duration::from_secs(1) {
        format!("{:.3} s", d.as_secs_f64())
    } else {
        format!("{:.1} ms", d.as_secs_f64() * 1_000.0)
    }
}

fn ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// The two path segments under `root` that the most files read sit in, as `name (count)`.
fn top_folders(root: &Path, calls: &[Call], op: Op, n: usize) -> String {
    let mut counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for c in calls.iter().filter(|c| c.op == op) {
        let Ok(rel) = c.path.strip_prefix(root) else {
            continue;
        };
        let key: Vec<String> = rel
            .components()
            .take(2)
            .map(|p| p.as_os_str().to_string_lossy().into_owned())
            .collect();
        *counts.entry(key.join("/")).or_default() += 1;
    }
    let mut sorted: Vec<(String, usize)> = counts.into_iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    sorted
        .into_iter()
        .take(n)
        .map(|(k, v)| format!("{k} ({v})"))
        .collect::<Vec<_>>()
        .join(", ")
}

// ------------------------------------------------------------------ the bench

struct Bench {
    root: PathBuf,
    fs: Arc<SlowFs>,
    documents: Arc<Documents>,
    blobs: Option<Arc<Blobs>>,
    service: ArchitectureService,
    repo: Option<RepoId>,
    first_reads: Vec<PathBuf>,
}

impl Bench {
    /// One scan: prints its phases and its JSON line.
    async fn run(&mut self, n: u32, args: &Args) {
        if args.evict {
            self.fs.evict();
        }
        let _ = self.fs.take_calls();
        let _ = self.fs.take_most_reading();
        let _ = self.documents.writes.take();
        let events: Mutex<Vec<(Duration, Progress)>> = Mutex::default();
        let fs = Arc::clone(&self.fs);
        let progress = |p: Progress| {
            events
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((fs.now(), p));
        };
        let token = CancellationToken::new();
        let stopper = args.stop_after.filter(|_| n == 1).map(|after| {
            let token = token.clone();
            let fs = Arc::clone(&self.fs);
            smol::spawn(async move {
                smol::Timer::after(after).await;
                token.cancel();
                fs.now()
            })
        });
        let opts = CallOptions::with_cancel(token.clone());
        let root_text = self.root.to_string_lossy().into_owned();
        let start = self.fs.now();
        let result: CoreResult<Discovered> = self
            .service
            .discover(&root_text, self.repo.as_ref(), &progress, &opts)
            .await;
        let end = self.fs.now();
        let calls = self.fs.take_calls();
        let most_reading = self.fs.take_most_reading();
        let store = self.documents.writes.take();
        let events = events.into_inner().unwrap_or_else(PoisonError::into_inner);
        let p = phases(start, end, &events, &calls);
        if n == 1 {
            self.first_reads = calls
                .iter()
                .filter(|c| c.op == Op::Read && c.start >= start)
                .map(|c| c.path.clone())
                .collect();
        }
        let stopped_at = match stopper {
            Some(task) if token.is_cancelled() => Some(task.await),
            _ => None,
        };
        print_run(n, &self.root, &p, &calls, most_reading, store, &events);
        let mut line = json!({
            "run": n,
            "root": root_text,
            "repo": self.repo.is_some(),
            "latencyMs": ms(args.slowness.read),
            "dirLatencyMs": ms(args.slowness.list),
            "totalMs": ms(p.total),
            "walkMs": ms(p.walk),
            "planMs": ms(p.plan),
            "readingMs": ms(p.reading),
            "detectMs": ms(p.detect),
            "savedMs": ms(p.saved),
            "dirsListed": p.lists.count,
            "slowLists": p.lists.slow,
            "stats": p.stats.count,
            "reads": p.reads.count,
            "slowReads": p.reads.slow,
            "maxReadsInFlight": most_reading,
            "filesKept": p.files_kept,
            "storeWrites": store.count,
            "storeBytesWritten": store.bytes,
        });
        match &result {
            Ok(found) => {
                let model = serde_json::to_string(&found.model).unwrap_or_default();
                let progress: String = events.iter().fold(String::new(), |mut s, (_, e)| {
                    let _ = write!(s, "{:?}:{};", e.phase, e.files);
                    s
                });
                let c = &found.model.coverage;
                println!(
                    "  model: {} files listed, {} read, {} bytes read, {} cuts, {} KiB of JSON",
                    c.files_listed,
                    c.files_read,
                    c.bytes_read,
                    c.cuts.len(),
                    model.len() / 1024
                );
                for cut in &c.cuts {
                    println!("    cut: {}: {}", cut.limit, cut.detail);
                }
                println!(
                    "  digests: model {}, progress {}",
                    sha256_hex(model.as_bytes()).get(..16).unwrap_or_default(),
                    sha256_hex(progress.as_bytes())
                        .get(..16)
                        .unwrap_or_default()
                );
                let derived = Derived::of(&self.root, &calls, &model);
                println!(
                    "  under a folder named DerivedData*: {} folders listed, {} files read, {} mentions in the model",
                    derived.lists, derived.reads, derived.mentions
                );
                if let Some(dir) = &args.dump {
                    let path = dir.join(format!("run-{n}.json"));
                    let written =
                        std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&path, &model));
                    if let Err(e) = written {
                        println!(
                            "  the model could not be written to {}: {e}",
                            path.display()
                        );
                    }
                }
                if let Some(obj) = line.as_object_mut() {
                    obj.insert("derivedLists".into(), json!(derived.lists));
                    obj.insert("derivedReads".into(), json!(derived.reads));
                    obj.insert("derivedMentions".into(), json!(derived.mentions));
                    obj.insert("filesListed".into(), json!(c.files_listed));
                    obj.insert("filesRead".into(), json!(c.files_read));
                    obj.insert("bytesRead".into(), json!(c.bytes_read));
                    obj.insert("cuts".into(), json!(c.cuts.len()));
                    obj.insert("modelBytes".into(), json!(model.len()));
                    obj.insert("modelSha256".into(), json!(sha256_hex(model.as_bytes())));
                    obj.insert(
                        "progressSha256".into(),
                        json!(sha256_hex(progress.as_bytes())),
                    );
                }
            }
            Err(e) => {
                println!(
                    "  the scan ended with {}: {}",
                    e.code(),
                    e.message().fallback
                );
                if let Some(obj) = line.as_object_mut() {
                    obj.insert("error".into(), json!(e.code().to_string()));
                }
            }
        }
        if let Some(at) = stopped_at {
            let took = end.saturating_sub(at);
            println!(
                "  stop: asked at {}, the scan returned {} later",
                secs(at.saturating_sub(start)),
                secs(took)
            );
            if let Some(obj) = line.as_object_mut() {
                obj.insert("stopMs".into(), json!(ms(took)));
            }
        }
        println!("scan-bench {line}");
    }

    /// The model of HEAD with an empty cache, then from the cache.
    async fn baseline(&self) {
        let (Some(repo), Some(blobs)) = (&self.repo, &self.blobs) else {
            return;
        };
        for label in ["empty cache", "cached"] {
            let _ = blobs.reads.take();
            let _ = blobs.lists.take();
            let _ = self.documents.reads.take();
            let _ = self.documents.writes.take();
            let since = Instant::now();
            let found = self
                .service
                .discover_at(repo, "HEAD", &CallOptions::default())
                .await;
            let took = since.elapsed();
            let reads = blobs.reads.take();
            let lists = blobs.lists.take();
            let store_reads = self.documents.reads.take();
            let store_writes = self.documents.writes.take();
            let rest = took
                .saturating_sub(reads.busy)
                .saturating_sub(lists.busy)
                .saturating_sub(store_reads.busy)
                .saturating_sub(store_writes.busy);
            println!("baseline (the model of HEAD, {label}): {}", secs(took));
            println!(
                "  tree listing: {} in {}; blob reads: {} in {} ({} KiB); cache: {} reads in {}, {} writes in {} ({} KiB)",
                lists.count,
                secs(lists.busy),
                reads.count,
                secs(reads.busy),
                reads.bytes / 1024,
                store_reads.count,
                secs(store_reads.busy),
                store_writes.count,
                secs(store_writes.busy),
                store_writes.bytes / 1024
            );
            println!("  detection, assembly and the rest: {}", secs(rest));
            match found {
                Ok(at) => println!(
                    "  {} files read, cached {}",
                    at.model.coverage.files_read, at.cached
                ),
                Err(e) => println!("  failed: {}: {}", e.code(), e.message().fallback),
            }
            println!(
                "scan-bench {}",
                json!({
                    "baseline": label,
                    "totalMs": ms(took),
                    "lists": lists.count,
                    "listMs": ms(lists.busy),
                    "blobReads": reads.count,
                    "blobReadMs": ms(reads.busy),
                    "storeReads": store_reads.count,
                    "storeWrites": store_writes.count,
                    "storeWriteMs": ms(store_writes.busy),
                    "storeBytesWritten": store_writes.bytes,
                    "restMs": ms(rest),
                })
            );
        }
    }

    /// The quick summaries of the repositories directly below the root, `runs` times (a later
    /// run shows what is reused).
    async fn summaries(&self, runs: u32) {
        let roots = child_repositories(&self.root);
        if roots.is_empty() {
            println!("summaries: no repository directly below the folder");
            return;
        }
        for n in 1..=runs.max(1) {
            let _ = self.fs.take_calls();
            let _ = self.documents.writes.take();
            let since = Instant::now();
            let found = self
                .service
                .summaries(&roots, &CallOptions::default())
                .await;
            let took = since.elapsed();
            let calls = self.fs.take_calls();
            let store = self.documents.writes.take();
            let reads = Calls::of(calls.iter().filter(|c| c.op == Op::Read));
            let lists = Calls::of(calls.iter().filter(|c| c.op == Op::List));
            println!(
                "summaries {n} of {} repositories: {} ({} folders listed, {} reads, {} of them slow; {} cache writes)",
                roots.len(),
                secs(took),
                lists.count,
                reads.count,
                reads.slow,
                store.count
            );
            if let Err(e) = found {
                println!("  failed: {}: {}", e.code(), e.message().fallback);
            }
            println!(
                "scan-bench {}",
                json!({ "summaries": roots.len(), "run": n, "totalMs": ms(took), "dirsListed": lists.count, "reads": reads.count, "slowReads": reads.slow, "storeWrites": store.count })
            );
        }
    }

    /// Reads the first run's files again through a fresh slow file system, `n` at a time.
    async fn replay(&self, args: &Args) {
        if self.first_reads.is_empty() {
            return;
        }
        for &n in &args.replay {
            let fs = Arc::new(SlowFs::new(args.slowness));
            let gate = Arc::new(async_lock::Semaphore::new(n.max(1)));
            let since = Instant::now();
            let tasks: Vec<_> = self
                .first_reads
                .iter()
                .cloned()
                .map(|path| {
                    let fs = Arc::clone(&fs);
                    let gate = Arc::clone(&gate);
                    smol::spawn(async move {
                        let _permit = gate.acquire_arc().await;
                        fs.read_file(&path, &CallOptions::default()).await.is_ok()
                    })
                })
                .collect();
            let mut ok = 0_usize;
            for task in tasks {
                ok += usize::from(task.await);
            }
            let took = since.elapsed();
            println!(
                "replay: {} files, {n} in flight: {} ({ok} read)",
                self.first_reads.len(),
                secs(took)
            );
            println!(
                "scan-bench {}",
                json!({ "replay": n, "files": self.first_reads.len(), "totalMs": ms(took), "latencyMs": ms(args.slowness.read), "slots": args.slowness.slots })
            );
        }
    }
}

fn print_run(
    n: u32,
    root: &Path,
    p: &Phases,
    calls: &[Call],
    most_reading: usize,
    store: Counted,
    events: &[(Duration, Progress)],
) {
    println!("run {n}: {}", secs(p.total));
    println!(
        "  walk: {} ({} folders listed, {} of them slow, {} inside the listings; {} other calls)",
        secs(p.walk),
        p.lists.count,
        p.lists.slow,
        secs(p.lists.busy),
        p.walk_other.count
    );
    println!("  plan: {}", secs(p.plan));
    println!(
        "  stat and read: {} ({} stats, {} inside them; {} reads, {} slow, {} inside them; at most {} reads at once)",
        secs(p.reading),
        p.stats.count,
        secs(p.stats.busy),
        p.reads.count,
        p.reads.slow,
        secs(p.reads.busy),
        most_reading
    );
    if p.reached_assembly {
        println!("  detect and assemble: {}", secs(p.detect));
        println!(
            "  saved file: {} ({} calls)",
            secs(p.saved),
            p.saved_calls.count
        );
    }
    println!(
        "  cache writes: {} in {} ({} KiB); progress: {} events, last reading count {}",
        store.count,
        secs(store.busy),
        store.bytes / 1024,
        events.len(),
        p.files_kept
    );
    let lists = top_folders(root, calls, Op::List, 5);
    if !lists.is_empty() {
        println!("  most folders listed under: {lists}");
    }
    let reads = top_folders(root, calls, Op::Read, 5);
    if !reads.is_empty() {
        println!("  most files read under: {reads}");
    }
}

async fn bench(args: Args) -> Result<(), String> {
    let env = IsolatedGitEnv::new();
    let mut root = match (&args.synthetic, &args.root) {
        (Some(dir), _) => {
            let written = synthetic::write(dir, args.projects, args.derived_files, &env)?;
            println!(
                "synthetic folder {}: {} files, {} repositories, {} files in their ignored build folders, {} under DerivedData-gestures",
                dir.display(),
                written.files,
                written.projects,
                written.ignored,
                written.derived
            );
            std::fs::canonicalize(dir).map_err(|e| format!("{}: {e}", dir.display()))?
        }
        (None, Some(dir)) => {
            std::fs::canonicalize(dir).map_err(|e| format!("{}: {e}", dir.display()))?
        }
        (None, None) => workspace_root(),
    };
    let mut resolved: Option<(RepositoryInfo, GitEngine)> = None;
    let mut blobs = None;
    let _engines = if args.repo {
        let copy = env.root().join("scanned");
        let copied = copy_walkable(&root, &copy)?;
        commit_copy(&env, &copy)?;
        println!(
            "repository: {copied} files copied into {} and committed",
            copy.display()
        );
        root = std::fs::canonicalize(&copy).map_err(|e| format!("{}: {e}", copy.display()))?;
        let engines = real_git_engine_factory(&env, RealGitEngineOptions::default())
            .await
            .map_err(|e| e.message().fallback.to_string())?;
        let mut engine = engines.engine();
        let timed = Arc::new(Blobs::new(Arc::clone(&engine.blob)));
        engine.blob = Arc::clone(&timed) as _;
        blobs = Some(timed);
        let info = engine
            .discovery
            .discover(&root, &CallOptions::default())
            .await
            .map_err(|e| e.message().fallback.to_string())?;
        resolved = Some((info, engine));
        Some(engines)
    } else {
        None
    };
    let cache_dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let documents = Arc::new(Documents::new(Arc::new(JsonFileDocumentStore::new(
        cache_dir.path(),
        Arc::new(OsFileSystem::new()) as Arc<dyn FileSystemPort>,
        None,
    ))));
    let fs = Arc::new(SlowFs::new(args.slowness));
    let repo = resolved.as_ref().map(|(info, _)| info.id.clone());
    let service = ArchitectureService::new(ArchitectureDeps {
        fs: Arc::clone(&fs) as Arc<dyn FileSystemPort>,
        repos: Arc::new(Repos(resolved)),
        settings: Arc::new(NoLayers),
        documents: Arc::clone(&documents) as Arc<dyn DocumentStorePort>,
        clock: Arc::new(SystemClock::new()),
        pool: Arc::new(Unblock),
        gateway: None,
        analysis_settings: Arc::new(DefaultAnalysis),
        random: Arc::new(ZeroRandom),
    });
    println!(
        "scanning {} ({}), first read {} ms, first listing {} ms, slots {}",
        root.display(),
        if repo.is_some() {
            "an open repository"
        } else {
            "a folder, no repository"
        },
        ms(args.slowness.read),
        ms(args.slowness.list),
        args.slowness
            .slots
            .map_or_else(|| "unlimited".to_owned(), |s| s.to_string())
    );
    let mut b = Bench {
        root,
        fs,
        documents,
        blobs,
        service,
        repo,
        first_reads: Vec::new(),
    };
    for n in 1..=args.runs.max(1) {
        b.run(n, &args).await;
    }
    b.baseline().await;
    if args.summaries {
        b.summaries(args.runs).await;
    }
    b.replay(&args).await;
    Ok(())
}

fn main() -> ExitCode {
    let args = match args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    match smol::block_on(bench(args)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("scan_bench: {e}");
            ExitCode::FAILURE
        }
    }
}
