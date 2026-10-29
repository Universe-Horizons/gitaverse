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
//! click through `xdotool`, which only this scenario needs), `100k` (the spike's history: the `git
//! fast-import` stream of `crates/gitaverse-desktop/examples/gpui_spike/repo.rs`, 100,000
//! commits with merged topic branches and tags, generated once into `target/memory/repo-100k`)
//! and any folder. The table gives the median, minimum and maximum of the runs. `--env KEY=VALUE`
//! passes variables to the app (an allocator setting, `VK_DRIVER_FILES` for another Vulkan
//! driver); `--breakdown` lists the largest mappings of the app's last run; `--budget-mb` fails
//! the task (exit code 1) when the median of the `100k` scenario is above the budget.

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
    /// The spike's 100,000-commit history.
    Large,
    /// A folder given on the command line.
    Folder(PathBuf),
}

impl Scenario {
    /// `empty`, `demo`, `100k`, or a folder.
    pub fn parse(text: &str) -> Self {
        match text {
            "empty" => Self::Empty,
            "demo" => Self::Demo,
            "100k" => Self::Large,
            other => Self::Folder(PathBuf::from(other)),
        }
    }

    /// The name in the table.
    pub fn label(&self) -> String {
        match self {
            Self::Empty => "empty".to_owned(),
            Self::Demo => "demo".to_owned(),
            Self::Large => "100k".to_owned(),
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

/// The runs of one scenario.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioResult {
    /// The scenario's label.
    pub label: String,
    /// One sample per run.
    pub samples: Vec<Sample>,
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
        let mut scenarios: Vec<Scenario> = args
            .options("--scenario")?
            .iter()
            .map(|s| Scenario::parse(s))
            .collect();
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

/// One run: start, wait, sample, stop. Returns the sample and the app's smaps breakdown.
fn run_once(
    binary: &Path,
    folder: Option<&Path>,
    demo: bool,
    work: &Path,
    options: &Options,
) -> Result<(Sample, Vec<(String, u64)>)> {
    let home = work.join("home");
    if home.exists() {
        std::fs::remove_dir_all(&home)
            .map_err(|e| io_error(&e, &format!("remove {}", home.display())))?;
    }
    std::fs::create_dir_all(&home)
        .map_err(|e| io_error(&e, &format!("create {}", home.display())))?;
    let runtime = work.join("runtime");
    std::fs::create_dir_all(&runtime)
        .map_err(|e| io_error(&e, &format!("create {}", runtime.display())))?;
    std::fs::set_permissions(
        &runtime,
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .map_err(|e| io_error(&e, &format!("protect {}", runtime.display())))?;
    let mut cmd = app_command(binary, folder, work, options);
    // Its own process group, so stopping it also stops Xvfb and the app's git children.
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn().map_err(|e| {
        io_error(
            &e,
            "run `dbus-run-session` (package dbus) and `xvfb-run` (package xvfb)",
        )
    })?;
    let measured = measure(&mut child, binary, demo, options);
    stop(&mut child);
    measured
}

/// The command of one run: the app under `xvfb-run` in its own session bus
/// (`dbus-run-session`), with the private `HOME` and XDG directories of
/// [`crate::a11y::isolated_env`] under `work` and none of the user's display, Wayland socket or
/// session bus ([`crate::a11y::CLEARED_ENV`]). Without that, on a Wayland session GPUI would
/// open the window on the user's compositor instead of Xvfb and use the user's session bus.
pub fn app_command(
    binary: &Path,
    folder: Option<&Path>,
    work: &Path,
    options: &Options,
) -> Command {
    let mut cmd = Command::new("dbus-run-session");
    cmd.args(["--", "xvfb-run", "-a", "-s", SCREEN])
        .arg(binary)
        .args(folder);
    for var in crate::a11y::CLEARED_ENV {
        cmd.env_remove(var);
    }
    cmd.envs(crate::a11y::isolated_env(work))
        .envs(options.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

fn measure(
    child: &mut Child,
    binary: &Path,
    demo: bool,
    options: &Options,
) -> Result<(Sample, Vec<(String, u64)>)> {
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
    if demo {
        open_demo(app)?;
    }
    std::thread::sleep(options.settle);
    if !Path::new(&format!("/proc/{app}")).exists() {
        return Err(xtask_error(
            ErrorCode::Internal,
            "xtask.memory.exited",
            "the app exited before it was measured".to_owned(),
        ));
    }
    let smaps = std::fs::read_to_string(format!("/proc/{app}/smaps")).unwrap_or_default();
    Ok((sample(app, binary), breakdown(&smaps)))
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
        let folder = match scenario {
            Scenario::Empty | Scenario::Demo => None,
            Scenario::Large => {
                let dir = work.join("repo-100k");
                ensure_large_repo(&dir, LARGE_COMMITS, out)?;
                Some(dir)
            }
            Scenario::Folder(path) => Some(path.clone()),
        };
        let mut result = ScenarioResult {
            label: scenario.label(),
            samples: Vec::new(),
        };
        let mut last_breakdown = Vec::new();
        for run in 1..=options.runs {
            let (s, map) = run_once(
                &binary,
                folder.as_deref(),
                *scenario == Scenario::Demo,
                &work,
                &options,
            )?;
            let _ = writeln!(
                out,
                "{} run {run}: {} MB PSS ({} processes)",
                result.label,
                mb(s.total.pss_kb),
                s.children + 1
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

#[cfg(test)]
mod tests;
