//! Unit-test helpers: render hunks as `git blame --porcelain` text (port of
//! `blame/__fixtures__/render.ts`) and a blame port over a `FakeProcessSpawner` (port of
//! `blame/__fixtures__/unit.ts`).

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_domain::{Oid, RepoRelativePath, Signature};
use gitaverse_git_exec::{
    ClassMax, GitExecutor, GitExecutorDeps, GitRunner, ProcessScheduler, ProcessSchedulerOptions,
    StderrClassifier,
};
use gitaverse_git_read::CapabilitiesOverride;
use gitaverse_git_read::test_support::{fake_installation, strip_prefix};
use gitaverse_kernel::{NoopMetrics, TimerSource};
use gitaverse_ports::{BlameHunk, ClockPort, FileSystemPort, ProcessSpawnerPort};
use gitaverse_testing::process::FakeProcessSpawner;
use gitaverse_testing::{FakeClock, FakeMetrics, InMemoryFileSystem};

use crate::engine::{GitCliBlame, GitCliBlameDeps, create_git_cli_blame};

/// Formats `+HHMM` from minutes.
pub(crate) fn tz(minutes: i32) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    let m = minutes.unsigned_abs();
    format!("{sign}{:02}{:02}", m / 60, m % 60)
}

/// Renders `hunks` the way git does: commit headers on the first entry of each commit, a
/// `filename` header again when the path differs from the one shown before.
pub(crate) fn render_porcelain(hunks: &[BlameHunk]) -> String {
    let mut shown: HashMap<&str, &str> = HashMap::new();
    let mut out = String::new();
    for h in hunks {
        writeln!(
            out,
            "{} {} {} {}",
            h.oid, h.orig_start, h.final_start, h.line_count
        )
        .unwrap();
        match shown.get(h.oid.as_str()) {
            None => {
                let (a, c) = (&h.author, &h.committer);
                writeln!(out, "author {}", a.name).unwrap();
                writeln!(out, "author-mail <{}>", a.email).unwrap();
                writeln!(out, "author-time {}", a.time).unwrap();
                writeln!(out, "author-tz {}", tz(a.offset_minutes)).unwrap();
                writeln!(out, "committer {}", c.name).unwrap();
                writeln!(out, "committer-mail <{}>", c.email).unwrap();
                writeln!(out, "committer-time {}", c.time).unwrap();
                writeln!(out, "committer-tz {}", tz(c.offset_minutes)).unwrap();
                writeln!(out, "summary {}", h.summary).unwrap();
                if let Some(p) = &h.previous {
                    writeln!(out, "previous {} {}", p.oid, p.path).unwrap();
                }
                if h.boundary {
                    out.push_str("boundary\n");
                }
                writeln!(out, "filename {}", h.path).unwrap();
                shown.insert(h.oid.as_str(), h.path.as_str());
            }
            Some(seen) if *seen != h.path.as_str() => {
                // git repeats `previous` with `filename` for each path of a multi-path commit.
                if let Some(p) = &h.previous {
                    writeln!(out, "previous {} {}", p.oid, p.path).unwrap();
                }
                writeln!(out, "filename {}", h.path).unwrap();
                shown.insert(h.oid.as_str(), h.path.as_str());
            }
            Some(_) => {}
        }
        for (i, line) in h.lines.iter().enumerate() {
            if i > 0 {
                let i = u32::try_from(i).unwrap();
                writeln!(out, "{} {} {}", h.oid, h.orig_start + i, h.final_start + i).unwrap();
            }
            writeln!(out, "\t{line}").unwrap();
        }
    }
    out
}

/// TS `porcelain`.
pub(crate) fn porcelain(hunks: &[BlameHunk]) -> String {
    render_porcelain(hunks)
}

/// One chunk per byte.
pub(crate) fn one_byte_chunks(bytes: &[u8]) -> Vec<&[u8]> {
    gitaverse_test_support::chunks::byte_by_byte(bytes)
}

/// Splits `bytes` at the given cuts (sorted, deduplicated, only those inside the input).
pub(crate) fn split_at<'a>(bytes: &'a [u8], cuts: &[usize]) -> Vec<&'a [u8]> {
    let mut points: Vec<usize> = cuts
        .iter()
        .copied()
        .filter(|&c| c > 0 && c < bytes.len())
        .collect();
    points.sort_unstable();
    points.dedup();
    let mut out = Vec::new();
    let mut start = 0;
    for c in points {
        out.push(&bytes[start..c]);
        start = c;
    }
    out.push(&bytes[start..]);
    out
}

/// The fixed test identity (`Ann <ann@example.com>`, 1700000000, UTC).
pub(crate) fn ann() -> Signature {
    Signature {
        name: "Ann".into(),
        email: "ann@example.com".into(),
        time: 1_700_000_000,
        offset_minutes: 0,
    }
}

/// A hunk of `oid` at `final_start` with fixed metadata (path `f.txt`, author Ann, summary
/// `subject`).
pub(crate) fn hunk(oid: &str, final_start: u32, lines: &[&str]) -> BlameHunk {
    BlameHunk {
        oid: Oid::parse(oid).unwrap(),
        final_start,
        line_count: u32::try_from(lines.len()).unwrap(),
        orig_start: final_start,
        path: RepoRelativePath::parse("f.txt").unwrap(),
        author: ann(),
        committer: ann(),
        summary: "subject".into(),
        previous: None,
        boundary: false,
        lines: lines.iter().map(|l| (*l).to_owned()).collect(),
    }
}

/// A blame port over a fake spawner (TS `UnitBlame`).
pub(crate) struct UnitBlame {
    pub(crate) blame: GitCliBlame,
    pub(crate) spawner: FakeProcessSpawner,
}

impl UnitBlame {
    /// argv (without the engine's global prefix) of spawn `i`.
    pub(crate) fn args(&self, i: usize) -> Vec<String> {
        self.spawner
            .calls()
            .get(i)
            .map(|c| strip_prefix(c.args()))
            .unwrap_or_default()
    }

    /// Every spawn's argv minus the global prefix.
    pub(crate) fn all_args(&self) -> Vec<Vec<String>> {
        self.spawner
            .calls()
            .iter()
            .map(|c| strip_prefix(c.args()))
            .collect()
    }
}

/// A blame port over a fake spawner; `cache_max_bytes: None` keeps the default cache.
pub(crate) fn unit_blame(cache_max_bytes: Option<usize>) -> UnitBlame {
    let spawner = FakeProcessSpawner::new();
    let clock = FakeClock::new();
    let timer: Arc<dyn TimerSource> = Arc::new(clock.clone());
    let scheduler = ProcessScheduler::new(ProcessSchedulerOptions {
        max_concurrent: 8,
        reserved_interactive: 1,
        per_repo_max: 8,
        clock: timer,
        metrics: Arc::new(NoopMetrics),
        aging: None,
        class_max: ClassMax::default(),
    })
    .unwrap();
    let executor = GitExecutor::new(GitExecutorDeps {
        spawner: Arc::new(spawner.clone()) as Arc<dyn ProcessSpawnerPort>,
        scheduler,
        clock: Arc::new(clock.clone()) as Arc<dyn ClockPort>,
        metrics: Arc::new(FakeMetrics::new()),
        classifier: Arc::new(StderrClassifier::new()),
        index_lock_retry_delay: Some(Duration::ZERO),
        exit_grace: None,
    });
    let blame = create_git_cli_blame(GitCliBlameDeps {
        installation: fake_installation("2.43.0"),
        executor: Arc::new(executor) as Arc<dyn GitRunner>,
        fs: Arc::new(InMemoryFileSystem::new()) as Arc<dyn FileSystemPort>,
        clock: Arc::new(clock) as Arc<dyn ClockPort>,
        capabilities_override: CapabilitiesOverride::default(),
        cache_max_bytes,
    });
    UnitBlame { blame, spawner }
}
