//! `measure-memory`: the memory budget of ADR-0006 decision 6 (≤ 250 MB total PSS with the 100k
//! repository open, release build, Xvfb at 1440×900), measured the way rust-port-plan.md
//! ("Wave 6 status", Budgets) reports it. Linux only: it reads `/proc`.
//!
//! For each scenario and run the task:
//!
//! 1. starts the release binary (`--binary`, or `target/release/gitaverse` after
//!    `cargo build --release -p gitaverse-desktop --bin gitaverse`) under
//!    `xvfb-run -s "-screen 0 1440x900x24"` in its own session bus (`dbus-run-session`), with a
//!    fresh `HOME` and XDG directories under `target/memory`, so no recent list or setting of
//!    the user is read, and without the user's `DISPLAY`, `WAYLAND_DISPLAY` or session bus, so
//!    the app draws on Xvfb even on a Wayland session;
//! 2. waits until the window is viewable (`xwininfo` on the app's display; without `xwininfo`
//!    only the settle time counts), then the settle time (default 8 s), so the first frame is
//!    drawn and the repository's first page of commits is loaded and painted;
//! 3. sums `Pss` of `/proc/<pid>/smaps_rollup` over the app and its child processes (git);
//! 4. stops the whole process group (Xvfb included).
//!
//! The scenarios are `empty` (the start screen), `demo` (the demo repository, opened with a
//! click through `xdotool`), `100k` (the spike's history: the `git fast-import` stream of
//! `crates/gitaverse-desktop/examples/gpui_spike/repo.rs`, 100,000 commits with merged topic
//! branches and tags, generated once into `target/memory/repo-100k`; only its first 600
//! commits load, the `DEFAULT_LIMIT` of `gitaverse-ui-repo`) and any folder. The scenarios of
//! the memory plan (docs/documentation/testing.md, "Memory scenarios") drive the app through
//! its test-only `GITAVERSE_MEMORY_*` knobs (`gitaverse-desktop`'s `memory_script`): the app
//! reports each step to a sync file and waits until the task has sampled it.
//!
//! - `history-100k`, `history-1m`: the whole history loaded, sampled, then one watcher refresh
//!   (a file of the working copy changes) and sampled again;
//! - `diff`: a 500k-line file with 5% of its lines changed, then a hover storm over it
//!   (`xdotool`), a rewritten 300k-line lockfile and a small file, each sampled ([`repos`]);
//! - `cycle`: the `100k` tab closed and reopened ten times, sampled after each;
//! - `tabs-<n>`: `n` small repositories (2,000 commits, 500 files, 50 branches, 200 tags each)
//!   open at once, every tab visited;
//! - `soak`: the `100k` history with 200 working-copy changes 300 ms apart, sampled every ten,
//!   then a minute idle; `all` is every scenario above.
//!
//! The table gives the median, minimum and maximum of the runs at each scenario's first phase.
//! `--report` adds each scenario's metrics against its target and the app's mappings by
//! category ([`report`]); targets are reported, not asserted. `--env KEY=VALUE` passes
//! variables to the app (an allocator setting, `VK_DRIVER_FILES` for another Vulkan driver);
//! `--breakdown` lists the largest mappings of the app's last run; `--budget-mb` fails the
//! task (exit code 1) when the median of the `100k` scenario is above the budget.

use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use gitaverse_kernel::{ErrorCode, Result};

use crate::{Args, cargo_program, io_error, usage_error, xtask_error};

/// The screen of the measurement (the window opens at 1440×900).
pub const SCREEN: &str = "-screen 0 1440x900x24 -nolisten tcp";

/// The window title the task waits for.
pub const WINDOW_TITLE: &str = "Gitaverse";

/// Commits of the `100k` scenario (the spike's `--commits` default).
pub const LARGE_COMMITS: u32 = 100_000;

/// Default number of runs per scenario (the reported value is their median).
pub const DEFAULT_RUNS: usize = 3;

/// Default settle time after the window is viewable.
pub const DEFAULT_SETTLE: Duration = Duration::from_secs(8);

/// How long the task waits for the app process and for its window.
const START_TIMEOUT: Duration = Duration::from_secs(30);

/// Mappings listed by `--breakdown`.
const BREAKDOWN_TOP: usize = 14;

/// Version of the generated repository; a new version regenerates the cache.
const REPO_VERSION: u32 = 1;

/// What the window shows while it is measured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scenario {
    /// The start screen (no folder on the command line).
    Empty,
    /// The demo repository, opened by a click on its row of the start screen (`xdotool`).
    Demo,
    /// The spike's 100,000-commit history, with the first 600 commits loaded.
    Large,
    /// `history-100k`, `history-1m`: the spike's history of that many commits, all loaded
    /// (`GITAVERSE_MEMORY_HISTORY_LIMIT`), then one watcher refresh.
    History(u32),
    /// `diff`: a 500k-line file with 5% of its lines changed and a rewritten 300k-line
    /// lockfile, each selected, with a hover storm over the first.
    Diff,
    /// `cycle`: the `100k` history's tab closed and reopened [`CYCLES`] times.
    Cycle(u32),
    /// `tabs-<n>`: `n` small repositories open at once, each tab visited.
    Tabs(u32),
    /// `soak`: the `100k` history with [`SOAK_TOUCHES`] watcher refreshes, then an idle minute.
    Soak,
    /// A folder given on the command line.
    Folder(PathBuf),
}

/// Times the `cycle` scenario closes and reopens the repository.
pub const CYCLES: u32 = 10;

/// Working-copy changes of the `soak` scenario, how often it makes one, how often it samples,
/// and how long it then stays idle.
pub const SOAK_TOUCHES: u32 = 200;
const SOAK_EVERY: Duration = Duration::from_millis(300);
const SOAK_SAMPLE_EVERY: u32 = 10;
const SOAK_IDLE: Duration = Duration::from_mins(1);

/// Wait before sampling a step of a scripted scenario (the "3 s" of each step).
const STEP_SETTLE: Duration = Duration::from_secs(3);

/// Mouse moves plus wheel clicks of the `diff` scenario's hover storm.
pub const HOVER_EVENTS: u32 = 200;

/// The file a scenario changes in the working copy to make the watcher refresh; removed before
/// every run, so the next run starts from the same working copy.
pub const TOUCH_FILE: &str = "memory-touch.txt";

/// Every scenario, in the order `--scenario all` measures them.
pub fn all_scenarios() -> Vec<Scenario> {
    vec![
        Scenario::Empty,
        Scenario::Demo,
        Scenario::Large,
        Scenario::History(LARGE_COMMITS),
        Scenario::History(1_000_000),
        Scenario::Diff,
        Scenario::Cycle(CYCLES),
        Scenario::Tabs(1),
        Scenario::Tabs(10),
        Scenario::Tabs(25),
        Scenario::Soak,
    ]
}

/// `100k`, `1m`, `2000`: a count with an optional `k` or `m` suffix.
pub fn parse_count(text: &str) -> Option<u32> {
    let (digits, factor) = match text.as_bytes().last() {
        Some(b'k') => (&text[..text.len() - 1], 1_000),
        Some(b'm') => (&text[..text.len() - 1], 1_000_000),
        _ => (text, 1),
    };
    digits
        .parse::<u32>()
        .ok()
        .and_then(|n| n.checked_mul(factor))
        .filter(|n| *n > 0)
}

/// A count as [`parse_count`] reads it back.
pub fn count_label(n: u32) -> String {
    if n.is_multiple_of(1_000_000) {
        format!("{}m", n / 1_000_000)
    } else if n.is_multiple_of(1_000) {
        format!("{}k", n / 1_000)
    } else {
        n.to_string()
    }
}

impl Scenario {
    /// `empty`, `demo`, `100k`, `history-<count>`, `diff`, `cycle`, `tabs-<n>`, `soak`, or a
    /// folder.
    pub fn parse(text: &str) -> Self {
        let named = match text {
            "empty" => Some(Self::Empty),
            "demo" => Some(Self::Demo),
            "100k" => Some(Self::Large),
            "diff" => Some(Self::Diff),
            "cycle" => Some(Self::Cycle(CYCLES)),
            "soak" => Some(Self::Soak),
            _ => text
                .strip_prefix("history-")
                .and_then(parse_count)
                .map(Self::History)
                .or_else(|| {
                    text.strip_prefix("tabs-")
                        .and_then(|n| n.parse().ok())
                        .filter(|n| *n > 0)
                        .map(Self::Tabs)
                }),
        };
        named.unwrap_or_else(|| Self::Folder(PathBuf::from(text)))
    }

    /// The name in the table.
    pub fn label(&self) -> String {
        match self {
            Self::Empty => "empty".to_owned(),
            Self::Demo => "demo".to_owned(),
            Self::Large => "100k".to_owned(),
            Self::History(n) => format!("history-{}", count_label(*n)),
            Self::Diff => "diff".to_owned(),
            Self::Cycle(_) => "cycle".to_owned(),
            Self::Tabs(n) => format!("tabs-{n}"),
            Self::Soak => "soak".to_owned(),
            Self::Folder(path) => path.display().to_string(),
        }
    }
}

/// Memory of one process, in kB (the unit of `/proc`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rollup {
    /// `Pss:` (proportional set size).
    pub pss_kb: u64,
    /// `Pss_Anon:` (heap and other anonymous memory).
    pub pss_anon_kb: u64,
    /// `Pss_File:` (the binary, shared libraries, fonts).
    pub pss_file_kb: u64,
    /// `Private_Clean:` plus `Private_Dirty:` (USS: pages no other process maps, so it does not
    /// change with the other processes of the machine, as the file part of PSS does).
    pub uss_kb: u64,
    /// `Rss:`, an upper bound of PSS whatever else runs.
    pub rss_kb: u64,
}

impl std::ops::AddAssign for Rollup {
    fn add_assign(&mut self, other: Self) {
        self.pss_kb += other.pss_kb;
        self.pss_anon_kb += other.pss_anon_kb;
        self.pss_file_kb += other.pss_file_kb;
        self.uss_kb += other.uss_kb;
        self.rss_kb += other.rss_kb;
    }
}

/// The kB value of the line `key` (`Pss:`, `VmHWM:`) of a `/proc` text; 0 when missing.
pub fn kb_field(text: &str, key: &str) -> u64 {
    text.lines()
        .find_map(|line| line.strip_prefix(key))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|kb| kb.parse().ok())
        .unwrap_or(0)
}

/// The fields of a `/proc/<pid>/smaps_rollup` text (missing fields are 0).
pub fn parse_rollup(text: &str) -> Rollup {
    Rollup {
        pss_kb: kb_field(text, "Pss:"),
        pss_anon_kb: kb_field(text, "Pss_Anon:"),
        pss_file_kb: kb_field(text, "Pss_File:"),
        uss_kb: kb_field(text, "Private_Clean:") + kb_field(text, "Private_Dirty:"),
        rss_kb: kb_field(text, "Rss:"),
    }
}

/// The parent pid of a `/proc/<pid>/stat` text. The command name (field 2) may hold spaces and
/// parentheses, so the fields are read after its last `)`.
pub fn parse_stat_ppid(text: &str) -> Option<u32> {
    let rest = &text[text.rfind(')')? + 1..];
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// `root` and every process below it, from `(pid, parent pid)` pairs; `root` first.
pub fn descendants(root: u32, processes: &[(u32, u32)]) -> Vec<u32> {
    let mut out = vec![root];
    let mut i = 0;
    while let Some(&pid) = out.get(i) {
        for &(child, parent) in processes {
            if parent == pid && !out.contains(&child) {
                out.push(child);
            }
        }
        i += 1;
    }
    out
}

/// PSS by mapping of a `/proc/<pid>/smaps` text, largest first, in kB: files by name, the
/// others by their pseudo-name (`[heap]`, `[anon]`, device files by path).
pub fn breakdown(smaps: &str) -> Vec<(String, u64)> {
    let mut by_name: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
    let mut current = String::new();
    for line in smaps.lines() {
        let first = line.split_whitespace().next().unwrap_or("");
        if first.contains('-') && first.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
            // A mapping header: address perms offset dev inode [path].
            let path = line.split_whitespace().nth(5).unwrap_or("[anon]");
            current = if path.starts_with('/') && !path.starts_with("/dev/") {
                path.rsplit('/').next().unwrap_or(path).to_owned()
            } else {
                path.to_owned()
            };
        } else if let Some(rest) = line.strip_prefix("Pss:") {
            let kb: u64 = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            *by_name.entry(current.clone()).or_default() += kb;
        }
    }
    let mut all: Vec<(String, u64)> = by_name.into_iter().filter(|(_, kb)| *kb > 0).collect();
    all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    all
}

/// The median of `values` (the mean of the middle two for an even count); 0 when empty.
pub fn median(values: &[u64]) -> u64 {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    match n {
        0 => 0,
        _ if n % 2 == 1 => sorted.get(n / 2).copied().unwrap_or(0),
        _ => {
            let a = sorted.get(n / 2 - 1).copied().unwrap_or(0);
            let b = sorted.get(n / 2).copied().unwrap_or(0);
            a.midpoint(b)
        }
    }
}

/// kB as MB (MiB, as `/proc` counts kB of 1,024 bytes), one decimal.
pub fn mb(kb: u64) -> String {
    let tenths = (kb * 10 + 512) / 1024;
    format!("{}.{}", tenths / 10, tenths % 10)
}

/// One measured run: the app plus its children, the app's peak RSS and how many children.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sample {
    /// Summed over the app and its child processes.
    pub total: Rollup,
    /// The app's own PSS.
    pub app_pss_kb: u64,
    /// The app's `VmHWM` (peak RSS).
    pub peak_rss_kb: u64,
    /// Child processes alive when sampled.
    pub children: usize,
    /// Other Gitaverse app processes of the machine (not of this run; any `gitaverse` binary or
    /// one named like the measured binary). They share the binary's and
    /// the GPU driver's pages, so PSS reads lower than on a quiet machine while they run.
    pub others: usize,
}

/// One run of a scenario: a sample per phase, in order (`settled` for the scenarios without
/// steps), and the app's mappings by [`report::CATEGORIES`] at the first phase.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Run {
    /// `(phase, sample)` in the order they were taken.
    pub phases: Vec<(String, Sample)>,
    /// PSS of the app by mapping category, in kB.
    pub categories: Vec<(&'static str, u64)>,
    /// Commits the app reported as loaded (scripted scenarios).
    pub commits: Option<u64>,
    /// The app's `GITAVERSE_REEXEC` once its window showed: `1` when it ran itself again with
    /// the narrowed GPU drivers, `fallback` when that failed, `None` when it did not re-exec
    /// (`gitaverse_desktop::gpu_env`, ADR-0006).
    pub reexec: Option<String>,
}

/// The runs of one scenario.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioResult {
    /// The scenario's label.
    pub label: String,
    /// The first phase of each run (the table's row).
    pub samples: Vec<Sample>,
    /// Every phase of each run (`--report`).
    pub runs: Vec<Run>,
}

impl ScenarioResult {
    /// The median total PSS, in kB.
    pub fn median_pss_kb(&self) -> u64 {
        median(&self.pick(|s| s.total.pss_kb))
    }

    fn pick(&self, f: impl Fn(&Sample) -> u64) -> Vec<u64> {
        self.samples.iter().map(f).collect()
    }
}

/// The report table: medians, with the PSS range of the runs.
pub fn format_table(results: &[ScenarioResult]) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{:<12} {:>4} {:>9} {:>15} {:>9} {:>9} {:>9} {:>9} {:>9} {:>9} {:>5}",
        "scenario",
        "runs",
        "PSS MB",
        "range",
        "app",
        "anon",
        "file",
        "USS",
        "RSS",
        "peak RSS",
        "procs"
    );
    for r in results {
        let pss = r.pick(|s| s.total.pss_kb);
        let range = format!(
            "{}-{}",
            mb(pss.iter().copied().min().unwrap_or(0)),
            mb(pss.iter().copied().max().unwrap_or(0))
        );
        let children = r.pick(|s| s.children as u64);
        let _ = writeln!(
            out,
            "{:<12} {:>4} {:>9} {:>15} {:>9} {:>9} {:>9} {:>9} {:>9} {:>9} {:>5}",
            r.label,
            r.samples.len(),
            mb(median(&pss)),
            range,
            mb(median(&r.pick(|s| s.app_pss_kb))),
            mb(median(&r.pick(|s| s.total.pss_anon_kb))),
            mb(median(&r.pick(|s| s.total.pss_file_kb))),
            mb(median(&r.pick(|s| s.total.uss_kb))),
            mb(median(&r.pick(|s| s.total.rss_kb))),
            mb(median(&r.pick(|s| s.peak_rss_kb))),
            1 + median(&children),
        );
    }
    out
}

/// The verdict line of `--budget-mb`; `None` when the result is within the budget.
pub fn over_budget(result: &ScenarioResult, budget_mb: u64) -> Option<String> {
    let median = result.median_pss_kb();
    (median > budget_mb * 1024).then(|| {
        format!(
            "over budget: {} median {} MB PSS > {budget_mb} MB",
            result.label,
            mb(median)
        )
    })
}

/// A small xorshift generator: the spike's `stats::Rng`, so the stream is the same history.
#[derive(Debug, Clone)]
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

struct Topic {
    slot: usize,
    tip: u32,
    remaining: u32,
}

struct Writer {
    out: String,
    mark: u32,
    time: i64,
    rng: Rng,
}

impl Writer {
    fn commit(
        &mut self,
        branch: &str,
        from: Option<u32>,
        merge: Option<u32>,
        subject: &str,
    ) -> u32 {
        self.mark += 1;
        self.time += 60 + i64::try_from(self.rng.below(600)).unwrap_or(0);
        let dev = self.rng.below(40);
        let m = self.mark;
        let _ = writeln!(self.out, "commit refs/heads/{branch}\nmark :{m}");
        for role in ["author", "committer"] {
            let _ = writeln!(
                self.out,
                "{role} Developer {dev} <dev{dev}@example.com> {} +0000",
                self.time
            );
        }
        let msg = format!("{subject} (#{m})\n");
        let _ = write!(self.out, "data {}\n{msg}", msg.len());
        if let Some(p) = from {
            let _ = writeln!(self.out, "from :{p}");
        }
        if let Some(q) = merge {
            let _ = writeln!(self.out, "merge :{q}");
        }
        self.out.push('\n');
        m
    }
}

const MAX_TOPICS: usize = 8;
const VERBS: [&str; 8] = [
    "Fix", "Add", "Refactor", "Speed up", "Document", "Remove", "Rename", "Test",
];
const NOUNS: [&str; 8] = [
    "lane layout",
    "status parser",
    "diff view",
    "remote fetch",
    "keyboard map",
    "theme tokens",
    "rebase journal",
    "blame cache",
];

/// The `git fast-import` stream of the spike's history (`gpui_spike/repo.rs`, which this copies
/// because `gitaverse-xtask` cannot depend on the GPUI example): a trunk, up to eight concurrent
/// topic branches merged back with merge commits, a few long-lived branches and a tag every
/// 2,000 trunk commits; `commits` commits, deterministic.
pub fn fast_import_stream(commits: u32) -> String {
    let mut w = Writer {
        out: String::with_capacity(commits as usize * 190),
        mark: 0,
        time: 1_600_000_000,
        rng: Rng::new(0x5eed_0006),
    };
    let mut free: Vec<usize> = (0..MAX_TOPICS).rev().collect();
    let mut topics: Vec<Topic> = Vec::new();
    let mut main = w.commit("main", None, None, "Initial commit");
    let mut trunk_count = 1u32;
    while w.mark < commits {
        let roll = w.rng.below(100);
        let verb = VERBS.get(index(w.rng.below(8))).copied().unwrap_or("Fix");
        let noun = NOUNS.get(index(w.rng.below(8))).copied().unwrap_or("graph");
        let subject = format!("{verb} {noun}");
        if roll < 7 && !free.is_empty() {
            let slot = free.pop().unwrap_or(0);
            // One topic in twenty is a long-lived branch (a release or a big feature).
            let remaining = if w.rng.below(20) == 0 {
                400 + w.rng.below(2_500)
            } else {
                1 + w.rng.below(40)
            };
            let tip = w.commit(&format!("topic/{slot}"), Some(main), None, &subject);
            topics.push(Topic {
                slot,
                tip,
                remaining: u32::try_from(remaining).unwrap_or(1),
            });
        } else if roll < 68 && !topics.is_empty() {
            let i = index(w.rng.below(topics.len() as u64));
            let Some(t) = topics.get_mut(i) else { continue };
            t.tip = w.commit(&format!("topic/{}", t.slot), Some(t.tip), None, &subject);
            t.remaining = t.remaining.saturating_sub(1);
            if t.remaining == 0 {
                let done = topics.swap_remove(i);
                let msg = format!("Merge branch 'topic/{}'", done.slot);
                main = w.commit("main", Some(main), Some(done.tip), &msg);
                trunk_count += 1;
                free.push(done.slot);
            }
        } else {
            main = w.commit("main", Some(main), None, &subject);
            trunk_count += 1;
            if trunk_count.is_multiple_of(2_000) {
                let _ = writeln!(
                    w.out,
                    "reset refs/tags/v{}\nfrom :{main}\n",
                    trunk_count / 2_000
                );
            }
        }
    }
    w.out
}

fn index(value: u64) -> usize {
    usize::try_from(value).unwrap_or(0)
}

/// Makes sure `dir` holds the `100k` history (generated once; `.memory-ready` records the
/// version and commit count).
///
/// # Errors
///
/// `Io` when the directory cannot be written, `GitFailed` when git fails.
pub fn ensure_large_repo(dir: &Path, commits: u32, out: &mut dyn Write) -> Result<()> {
    let ready = dir.join(".memory-ready");
    let stamp = format!("{REPO_VERSION} {commits}");
    if std::fs::read_to_string(&ready).is_ok_and(|s| s.trim() == stamp) {
        return Ok(());
    }
    let _ = writeln!(
        out,
        "generating the {commits}-commit repository in {}",
        dir.display()
    );
    if dir.exists() {
        std::fs::remove_dir_all(dir)
            .map_err(|e| io_error(&e, &format!("remove {}", dir.display())))?;
    }
    std::fs::create_dir_all(dir).map_err(|e| io_error(&e, &format!("create {}", dir.display())))?;
    git(dir, &["init", "-q", "-b", "main", "."], None)?;
    git(
        dir,
        &["fast-import", "--quiet"],
        Some(fast_import_stream(commits).as_bytes()),
    )?;
    git(dir, &["commit-graph", "write", "--reachable"], None)?;
    std::fs::write(&ready, stamp).map_err(|e| io_error(&e, &format!("write {}", ready.display())))
}

/// Runs git in `dir` without the user's or the system's configuration.
fn git(dir: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<()> {
    let mut child = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| io_error(&e, &format!("run git {args:?}")))?;
    if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
        pipe.write_all(bytes)
            .map_err(|e| io_error(&e, &format!("write to git {args:?}")))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| io_error(&e, &format!("wait for git {args:?}")))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(xtask_error(
            ErrorCode::GitFailed,
            "xtask.memory.git",
            format!(
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ))
    }
}

/// Every process of the system as `(pid, parent pid)`.
fn processes() -> Vec<(u32, u32)> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .filter_map(|e| {
            let pid: u32 = e.ok()?.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            Some((pid, parse_stat_ppid(&stat)?))
        })
        .collect()
}

/// The app below `root`: the first process whose executable is `binary`.
fn find_app(root: u32, binary: &Path) -> Option<u32> {
    descendants(root, &processes())
        .into_iter()
        .find(|pid| std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|exe| exe == binary))
}

/// The app's variable that tells whether it re-executed with narrowed GPU drivers.
const REEXEC_ENV: &str = "GITAVERSE_REEXEC";

/// How a run's line names [`Run::reexec`].
pub fn reexec_note(reexec: Option<&str>) -> String {
    match reexec {
        Some("1") => "narrowed GPU drivers".to_owned(),
        Some(other) => format!("GPU re-exec {other}"),
        None => "no GPU re-exec".to_owned(),
    }
}

/// `KEY` of a `/proc/<pid>/environ` text (NUL-separated `KEY=VALUE`).
pub fn environ_var(environ: &[u8], key: &str) -> Option<String> {
    environ.split(|b| *b == 0).find_map(|entry| {
        let text = std::str::from_utf8(entry).ok()?;
        let (k, v) = text.split_once('=')?;
        (k == key).then(|| v.to_owned())
    })
}

/// An X client `program` on the app's display: `DISPLAY` and `XAUTHORITY` as xvfb-run set them
/// for the app.
fn x_client(app: u32, program: &str) -> Command {
    let environ = std::fs::read(format!("/proc/{app}/environ")).unwrap_or_default();
    let mut cmd = Command::new(program);
    for key in ["DISPLAY", "XAUTHORITY"] {
        if let Some(value) = environ_var(&environ, key) {
            cmd.env(key, value);
        }
    }
    cmd.stdin(Stdio::null()).stderr(Stdio::null());
    cmd
}

/// Waits until the window titled [`WINDOW_TITLE`] is viewable. Without `xwininfo` it returns
/// at once, and the settle time alone covers the window and its first frame.
fn wait_for_window(app: u32) -> Result<()> {
    let started = Instant::now();
    while started.elapsed() < START_TIMEOUT {
        let output = x_client(app, "xwininfo")
            .args(["-name", WINDOW_TITLE])
            .output();
        match output {
            Err(_) => return Ok(()),
            Ok(o) if String::from_utf8_lossy(&o.stdout).contains("IsViewable") => return Ok(()),
            Ok(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    Err(xtask_error(
        ErrorCode::Timeout,
        "xtask.memory.window",
        format!("no viewable `{WINDOW_TITLE}` window after {START_TIMEOUT:?}"),
    ))
}

/// Opens the demo: a click on its row of the start screen, which is the centre of the
/// 1440×900 window.
fn open_demo(app: u32) -> Result<()> {
    // The start screen's rows appear with the first frame, shortly after the window maps (later
    // on a busy machine).
    std::thread::sleep(Duration::from_secs(3));
    let status = x_client(app, "xdotool")
        .args(["mousemove", "720", "450", "click", "1"])
        .stdout(Stdio::null())
        .status()
        .map_err(|e| io_error(&e, "run `xdotool` (the demo scenario needs it)"))?;
    if status.success() {
        Ok(())
    } else {
        Err(xtask_error(
            ErrorCode::Internal,
            "xtask.memory.demo",
            "`xdotool` could not click the demo row".to_owned(),
        ))
    }
}

/// The file name of a `/proc/<pid>/exe` link; a binary replaced by a rebuild reads
/// `<path> (deleted)`.
pub fn exe_name(link: &str) -> String {
    let path = link.strip_suffix(" (deleted)").unwrap_or(link);
    path.rsplit('/').next().unwrap_or(path).to_owned()
}

/// The memory of `app` and its child processes now.
fn sample(app: u32, binary: &Path) -> Sample {
    let all = processes();
    let tree = descendants(app, &all);
    let mut s = Sample {
        children: tree.len().saturating_sub(1),
        others: all
            .iter()
            .filter(|(pid, _)| !tree.contains(pid))
            .filter(|(pid, _)| {
                std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|exe| {
                    let name = exe_name(&exe.to_string_lossy());
                    name == "gitaverse" || Some(name.as_ref()) == binary.file_name()
                })
            })
            .count(),
        ..Sample::default()
    };
    for pid in &tree {
        let rollup = parse_rollup(
            &std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).unwrap_or_default(),
        );
        if *pid == app {
            s.app_pss_kb = rollup.pss_kb;
        }
        s.total += rollup;
    }
    let status = std::fs::read_to_string(format!("/proc/{app}/status")).unwrap_or_default();
    s.peak_rss_kb = kb_field(&status, "VmHWM:");
    s
}

/// Stops the process group of `child` (xvfb-run, Xvfb and the app) and reaps it.
fn stop(child: &mut Child) {
    let group = format!("-{}", child.id());
    for signal in ["-TERM", "-KILL"] {
        let _ = Command::new("kill")
            .args([signal, "--", &group])
            .stderr(Stdio::null())
            .status();
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(5) {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let _ = child.wait();
}

/// The parsed command line.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// The binary to measure; `None` builds the release binary.
    pub binary: Option<PathBuf>,
    /// The scenarios, in order.
    pub scenarios: Vec<Scenario>,
    /// Runs per scenario.
    pub runs: usize,
    /// Wait after the window is viewable.
    pub settle: Duration,
    /// `--budget-mb`: the `100k` median must not be above it.
    pub budget_mb: Option<u64>,
    /// Extra environment of the app.
    pub env: Vec<(String, String)>,
    /// Print the largest mappings of each scenario's last run.
    pub breakdown: bool,
    /// `--report`: print each scenario's metrics against its target and the app's mappings by
    /// category ([`report`]).
    pub report: bool,
}

impl Options {
    /// Reads the task's arguments.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a malformed number, `--env` without `=`, or `--budget-mb` without
    /// the `100k` scenario.
    pub fn parse(args: &mut Args) -> Result<Self> {
        let number = |name: &str, value: Option<String>| -> Result<Option<u64>> {
            value
                .map(|v| {
                    v.parse::<u64>()
                        .map_err(|_| usage_error(&format!("{name} {v:?} is not a whole number")))
                })
                .transpose()
        };
        let binary = args.option("--binary")?.map(PathBuf::from);
        let mut scenarios: Vec<Scenario> = Vec::new();
        for name in args.options("--scenario")? {
            if name == "all" {
                scenarios.extend(all_scenarios());
            } else {
                scenarios.push(Scenario::parse(&name));
            }
        }
        if scenarios.is_empty() {
            scenarios = vec![Scenario::Empty, Scenario::Large];
        }
        let runs = number("--runs", args.option("--runs")?)?
            .map_or(DEFAULT_RUNS, |n| usize::try_from(n).unwrap_or(DEFAULT_RUNS))
            .max(1);
        let settle = number("--settle-secs", args.option("--settle-secs")?)?
            .map_or(DEFAULT_SETTLE, Duration::from_secs);
        let budget_mb = number("--budget-mb", args.option("--budget-mb")?)?;
        let env = args
            .options("--env")?
            .into_iter()
            .map(|kv| {
                kv.split_once('=')
                    .map(|(k, v)| (k.to_owned(), v.to_owned()))
                    .ok_or_else(|| usage_error(&format!("--env {kv:?} is not KEY=VALUE")))
            })
            .collect::<Result<Vec<_>>>()?;
        let breakdown = args.flag("--breakdown");
        let report = args.flag("--report");
        args.finish()?;
        if budget_mb.is_some() && !scenarios.contains(&Scenario::Large) {
            return Err(usage_error("--budget-mb needs the 100k scenario"));
        }
        Ok(Self {
            binary,
            scenarios,
            runs,
            settle,
            budget_mb,
            env,
            breakdown,
            report,
        })
    }
}

/// The release binary: `--binary`, or a fresh `cargo build --release`.
fn release_binary(options: &Options, root: &Path) -> Result<PathBuf> {
    if let Some(binary) = &options.binary {
        return std::fs::canonicalize(binary)
            .map_err(|e| io_error(&e, &format!("find {}", binary.display())));
    }
    let status = Command::new(cargo_program())
        .current_dir(root)
        .args([
            "build",
            "--release",
            "--package",
            "gitaverse-desktop",
            "--bin",
            "gitaverse",
        ])
        .status()
        .map_err(|e| io_error(&e, "run `cargo build --release`"))?;
    if !status.success() {
        return Err(xtask_error(
            ErrorCode::Internal,
            "xtask.memory.build",
            "`cargo build --release -p gitaverse-desktop` failed".to_owned(),
        ));
    }
    let binary = root.join("target/release/gitaverse");
    std::fs::canonicalize(&binary).map_err(|e| io_error(&e, &format!("find {}", binary.display())))
}

/// What one run of a scenario opens and sets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// Folders on the command line.
    pub folders: Vec<PathBuf>,
    /// The app's test-only knobs (`GITAVERSE_MEMORY_*`).
    pub env: Vec<(String, String)>,
}

/// The folders and knobs of `scenario`, generating its repositories under `work` first.
///
/// # Errors
///
/// `Io` and `GitFailed` when a repository cannot be generated.
pub fn plan(scenario: &Scenario, work: &Path, out: &mut dyn Write) -> Result<Plan> {
    let large = |out: &mut dyn Write| -> Result<PathBuf> {
        let dir = work.join("repo-100k");
        ensure_large_repo(&dir, LARGE_COMMITS, out)?;
        Ok(dir)
    };
    let sync = work.join("sync").display().to_string();
    let script = |value: String| {
        vec![
            ("GITAVERSE_MEMORY_SCRIPT".to_owned(), value),
            ("GITAVERSE_MEMORY_SYNC".to_owned(), sync.clone()),
        ]
    };
    Ok(match scenario {
        Scenario::Empty | Scenario::Demo => Plan::default(),
        Scenario::Large => Plan {
            folders: vec![large(out)?],
            env: Vec::new(),
        },
        Scenario::History(n) => {
            let dir = if *n == LARGE_COMMITS {
                large(out)?
            } else {
                let dir = work.join(format!("repo-{}", count_label(*n)));
                ensure_large_repo(&dir, *n, out)?;
                dir
            };
            let mut env = script("refresh".to_owned());
            env.push(("GITAVERSE_MEMORY_HISTORY_LIMIT".to_owned(), n.to_string()));
            Plan {
                folders: vec![dir],
                env,
            }
        }
        Scenario::Diff => {
            let dir = work.join("repo-diff");
            repos::ensure_diff_repo(&dir, repos::DIFF_LINES, repos::LOCK_LINES, out)?;
            Plan {
                folders: vec![dir],
                env: script(format!("select:{}", repos::DIFF_FILES.join(","))),
            }
        }
        Scenario::Cycle(n) => Plan {
            folders: vec![large(out)?],
            env: script(format!("cycle:{n}")),
        },
        Scenario::Tabs(n) => {
            let mut folders = Vec::new();
            for i in 0..*n {
                let dir = work.join(format!("tabs-{i}"));
                repos::ensure_small_repo(&dir, 0x7ab5_0000 + u64::from(i), out)?;
                folders.push(dir);
            }
            Plan {
                folders,
                env: script("visit-tabs".to_owned()),
            }
        }
        Scenario::Soak => Plan {
            folders: vec![large(out)?],
            env: script("ready".to_owned()),
        },
        Scenario::Folder(path) => Plan {
            folders: vec![path.clone()],
            env: Vec::new(),
        },
    })
}

/// Makes a fresh directory (removing what it held).
fn fresh_dir(dir: &Path) -> Result<()> {
    if dir.exists() {
        std::fs::remove_dir_all(dir)
            .map_err(|e| io_error(&e, &format!("remove {}", dir.display())))?;
    }
    std::fs::create_dir_all(dir).map_err(|e| io_error(&e, &format!("create {}", dir.display())))
}

/// One run: start, drive the scenario's steps, sample each, stop. Returns the run and the app's
/// smaps breakdown at its first phase.
fn run_once(
    binary: &Path,
    scenario: &Scenario,
    plan: &Plan,
    work: &Path,
    options: &Options,
) -> Result<(Run, Vec<(String, u64)>)> {
    fresh_dir(&work.join("home"))?;
    let runtime = work.join("runtime");
    std::fs::create_dir_all(&runtime)
        .map_err(|e| io_error(&e, &format!("create {}", runtime.display())))?;
    std::fs::set_permissions(
        &runtime,
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .map_err(|e| io_error(&e, &format!("protect {}", runtime.display())))?;
    let sync = work.join("sync");
    for file in [sync.clone(), go_file(&sync)] {
        let _ = std::fs::remove_file(file);
    }
    for folder in &plan.folders {
        let _ = std::fs::remove_file(folder.join(TOUCH_FILE));
    }
    let mut cmd = app_command(binary, &plan.folders, &plan.env, work, options);
    // Its own process group, so stopping it also stops Xvfb and the app's git children.
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn().map_err(|e| {
        io_error(
            &e,
            "run `dbus-run-session` (package dbus) and `xvfb-run` (package xvfb)",
        )
    })?;
    let measured = measure(&mut child, binary, scenario, plan, &sync, options);
    stop(&mut child);
    for folder in &plan.folders {
        let _ = std::fs::remove_file(folder.join(TOUCH_FILE));
    }
    measured
}

/// The command of one run: the app under `xvfb-run` in its own session bus
/// (`dbus-run-session`), with the private `HOME` and XDG directories of
/// [`crate::a11y::isolated_env`] under `work` and none of the user's display, Wayland socket or
/// session bus ([`crate::a11y::CLEARED_ENV`]). Without that, on a Wayland session GPUI would
/// open the window on the user's compositor instead of Xvfb and use the user's session bus.
/// `knobs` are the scenario's `GITAVERSE_MEMORY_*` variables.
pub fn app_command(
    binary: &Path,
    folders: &[PathBuf],
    knobs: &[(String, String)],
    work: &Path,
    options: &Options,
) -> Command {
    let mut cmd = Command::new("dbus-run-session");
    cmd.args(["--", "xvfb-run", "-a", "-s", SCREEN])
        .arg(binary)
        .args(folders);
    for var in crate::a11y::CLEARED_ENV {
        cmd.env_remove(var);
    }
    cmd.envs(crate::a11y::isolated_env(work))
        .envs(knobs.iter().map(|(k, v)| (k, v)))
        .envs(options.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

/// The file the app's memory script waits on: the number of the last step measured.
pub fn go_file(sync: &Path) -> PathBuf {
    let mut name = sync.as_os_str().to_owned();
    name.push(".go");
    PathBuf::from(name)
}

/// The event of step `step` in a sync file text (`<step> <event>` lines).
pub fn sync_event(text: &str, step: u32) -> Option<String> {
    text.lines().find_map(|line| {
        let (n, event) = line.split_once(' ')?;
        (n.parse::<u32>().ok()? == step).then(|| event.to_owned())
    })
}

/// The app of one run while its steps are driven and sampled.
struct Driver<'a> {
    app: u32,
    binary: &'a Path,
    sync: &'a Path,
    step: u32,
    run: Run,
    smaps: Vec<(String, u64)>,
}

impl Driver<'_> {
    fn alive(&self) -> Result<()> {
        if Path::new(&format!("/proc/{}", self.app)).exists() {
            Ok(())
        } else {
            Err(xtask_error(
                ErrorCode::Internal,
                "xtask.memory.exited",
                "the app exited before it was measured".to_owned(),
            ))
        }
    }

    /// Samples the app as phase `label`; the first phase also records its mappings.
    fn sample(&mut self, label: &str) -> Result<()> {
        self.alive()?;
        if self.run.phases.is_empty() {
            let smaps =
                std::fs::read_to_string(format!("/proc/{}/smaps", self.app)).unwrap_or_default();
            self.smaps = breakdown(&smaps);
            let name = self
                .binary
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.run.categories = report::categories(&self.smaps, &name);
        }
        let s = sample(self.app, self.binary);
        self.run.phases.push((label.to_owned(), s));
        Ok(())
    }

    /// Waits for the script's next step and returns its event.
    fn next_event(&mut self, timeout: Duration) -> Result<String> {
        let started = Instant::now();
        let step = self.step + 1;
        loop {
            let text = std::fs::read_to_string(self.sync).unwrap_or_default();
            if let Some(event) = sync_event(&text, step) {
                self.step = step;
                return Ok(event);
            }
            self.alive()?;
            if started.elapsed() > timeout {
                return Err(xtask_error(
                    ErrorCode::Timeout,
                    "xtask.memory.script",
                    format!("the app's memory script did not reach step {step} in {timeout:?}"),
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Lets the script go on past the current step.
    fn go(&self) -> Result<()> {
        let go = go_file(self.sync);
        std::fs::write(&go, self.step.to_string())
            .map_err(|e| io_error(&e, &format!("write {}", go.display())))
    }

    /// The next event, a wait of `settle`, a sample named `label` (the event when `None`), go.
    fn step(&mut self, label: Option<&str>, settle: Duration, timeout: Duration) -> Result<String> {
        let event = self.next_event(timeout)?;
        std::thread::sleep(settle);
        self.sample(label.unwrap_or(&event))?;
        self.go()?;
        Ok(event)
    }
}

/// How long the launch folders may take to open (1M commits load for minutes).
const READY_TIMEOUT: Duration = Duration::from_mins(30);
/// How long a later step may take.
const EVENT_TIMEOUT: Duration = Duration::from_mins(10);

/// Changes the scenario's watched working copy (a new line in [`TOUCH_FILE`]).
fn touch(folder: &Path, n: u32) -> Result<()> {
    let path = folder.join(TOUCH_FILE);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| io_error(&e, &format!("open {}", path.display())))?;
    writeln!(file, "change {n}").map_err(|e| io_error(&e, &format!("write {}", path.display())))
}

/// The `diff` scenario's hover storm: [`HOVER_EVENTS`] mouse moves and wheel clicks over the
/// lower half of the window, where the diff pane is.
fn hover_storm(app: u32) -> Result<()> {
    let mut args = Vec::new();
    for k in 0..HOVER_EVENTS / 2 {
        args.extend([
            "mousemove".to_owned(),
            (300 + (k * 37) % 800).to_string(),
            (520 + (k * 53) % 340).to_string(),
            "click".to_owned(),
            if k % 20 < 10 { "5" } else { "4" }.to_owned(),
        ]);
    }
    let status = x_client(app, "xdotool")
        .args(&args)
        .stdout(Stdio::null())
        .status()
        .map_err(|e| io_error(&e, "run `xdotool` (the diff scenario needs it)"))?;
    if status.success() {
        Ok(())
    } else {
        Err(xtask_error(
            ErrorCode::Internal,
            "xtask.memory.hover",
            "`xdotool` could not move the pointer".to_owned(),
        ))
    }
}

fn measure(
    child: &mut Child,
    binary: &Path,
    scenario: &Scenario,
    plan: &Plan,
    sync: &Path,
    options: &Options,
) -> Result<(Run, Vec<(String, u64)>)> {
    let started = Instant::now();
    let app = loop {
        if let Some(pid) = find_app(child.id(), binary) {
            break pid;
        }
        if started.elapsed() > START_TIMEOUT || matches!(child.try_wait(), Ok(Some(_))) {
            return Err(xtask_error(
                ErrorCode::Internal,
                "xtask.memory.start",
                format!("{} did not start under xvfb-run", binary.display()),
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    wait_for_window(app)?;
    // The exec keeps the PID, so `app` is the process that drew the window.
    let reexec = std::fs::read(format!("/proc/{app}/environ"))
        .ok()
        .and_then(|e| environ_var(&e, REEXEC_ENV));
    let mut d = Driver {
        app,
        binary,
        sync,
        step: 0,
        run: Run {
            reexec,
            ..Run::default()
        },
        smaps: Vec::new(),
    };
    let settle = options.settle;
    let folder = plan.folders.first().cloned().unwrap_or_default();
    // The first event of every script: `ready <tabs> <commits>`.
    let ready = |d: &mut Driver<'_>, label: &str| -> Result<()> {
        let event = d.step(Some(label), settle, READY_TIMEOUT)?;
        d.run.commits = event.split_whitespace().nth(2).and_then(|c| c.parse().ok());
        Ok(())
    };
    match scenario {
        Scenario::Empty | Scenario::Large | Scenario::Folder(_) => {
            std::thread::sleep(settle);
            d.sample("settled")?;
        }
        Scenario::Demo => {
            open_demo(app)?;
            std::thread::sleep(settle);
            d.sample("settled")?;
        }
        Scenario::History(_) => {
            ready(&mut d, "loaded")?;
            touch(&folder, 0)?;
            d.step(Some("refreshed"), STEP_SETTLE, EVENT_TIMEOUT)?;
        }
        Scenario::Diff => {
            ready(&mut d, "ready")?;
            let [big, lock, small] = repos::DIFF_FILES;
            for (file, label) in [(big, "big"), (lock, "lockfile"), (small, "small")] {
                let event = d.next_event(EVENT_TIMEOUT)?;
                if event != format!("selected {file}") {
                    return Err(xtask_error(
                        ErrorCode::Internal,
                        "xtask.memory.script",
                        format!("expected the selection of {file}, the app reported {event:?}"),
                    ));
                }
                std::thread::sleep(STEP_SETTLE);
                d.sample(label)?;
                if label == "big" {
                    hover_storm(app)?;
                    std::thread::sleep(STEP_SETTLE);
                    d.sample("hover")?;
                }
                d.go()?;
            }
        }
        Scenario::Cycle(n) => {
            ready(&mut d, "opened 0")?;
            for _ in 0..2 * n {
                d.step(None, STEP_SETTLE, EVENT_TIMEOUT)?;
            }
        }
        Scenario::Tabs(_) => {
            ready(&mut d, "ready")?;
            d.step(Some("visited"), settle, EVENT_TIMEOUT)?;
        }
        Scenario::Soak => {
            ready(&mut d, "ready")?;
            touch(&folder, 0)?;
            std::thread::sleep(STEP_SETTLE);
            d.sample("touch 0")?;
            for k in 1..=SOAK_TOUCHES {
                std::thread::sleep(SOAK_EVERY);
                touch(&folder, k)?;
                if k.is_multiple_of(SOAK_SAMPLE_EVERY) {
                    d.sample(&format!("touch {k}"))?;
                }
            }
            std::thread::sleep(SOAK_IDLE);
            d.sample("idle")?;
        }
    }
    Ok((d.run, d.smaps))
}

/// `cargo xtask measure-memory`.
///
/// # Errors
///
/// `InvalidArgument` for bad arguments, `Io`, `GitFailed` and `Internal` when the build, the
/// repository or a run fails.
pub fn command(args: &mut Args, root: &Path, out: &mut dyn Write) -> Result<u8> {
    let options = Options::parse(args)?;
    let binary = release_binary(&options, root)?;
    let work = root.join("target/memory");
    let mut results = Vec::new();
    for scenario in &options.scenarios {
        let plan = plan(scenario, &work, out)?;
        let mut result = ScenarioResult {
            label: scenario.label(),
            samples: Vec::new(),
            runs: Vec::new(),
        };
        let mut last_breakdown = Vec::new();
        for run in 1..=options.runs {
            let (r, map) = run_once(&binary, scenario, &plan, &work, &options)?;
            let Some((_, s)) = r.phases.first().cloned() else {
                continue;
            };
            let phases: Vec<String> = r
                .phases
                .iter()
                .skip(1)
                .map(|(label, p)| format!("{label} {}", mb(p.total.pss_kb)))
                .collect();
            let _ = writeln!(
                out,
                "{} run {run}: {} MB PSS ({} processes, {}){}",
                result.label,
                mb(s.total.pss_kb),
                s.children + 1,
                reexec_note(r.reexec.as_deref()),
                if phases.is_empty() {
                    String::new()
                } else {
                    format!("; {}", phases.join(", "))
                }
            );
            if s.others > 0 {
                let _ = writeln!(
                    out,
                    "  note: {} other gitaverse processes were running; they share pages with \
                     this one, so its PSS reads lower than on a quiet machine",
                    s.others
                );
            }
            result.samples.push(s);
            result.runs.push(r);
            last_breakdown = map;
        }
        if options.breakdown {
            let _ = writeln!(
                out,
                "{} largest mappings of the app (MB PSS):",
                result.label
            );
            for (name, kb) in last_breakdown.iter().take(BREAKDOWN_TOP) {
                let _ = writeln!(out, "  {:>7}  {name}", mb(*kb));
            }
        }
        results.push(result);
    }
    let write = |out: &mut dyn Write, text: &str| {
        out.write_all(text.as_bytes())
            .map_err(|e| io_error(&e, "write the report"))
    };
    write(out, "\n")?;
    write(out, &format_table(&results))?;
    if results.iter().any(|r| r.label == Scenario::Large.label()) {
        write(
            out,
            "100k: the first 600 commits loaded (DEFAULT_LIMIT), not the whole history \
             (history-100k loads it all)\n",
        )?;
    }
    if options.report {
        write(out, "\n")?;
        write(out, &report::format_report(&results))?;
    }
    let Some(budget) = options.budget_mb else {
        return Ok(0);
    };
    let large = Scenario::Large.label();
    let verdict = results
        .iter()
        .filter(|r| r.label == large)
        .find_map(|r| over_budget(r, budget));
    if let Some(line) = verdict {
        write(out, &format!("{line}\n"))?;
        return Ok(1);
    }
    write(out, &format!("within the {budget} MB budget\n"))?;
    Ok(0)
}

pub mod report;
pub mod repos;

#[cfg(test)]
mod tests;
