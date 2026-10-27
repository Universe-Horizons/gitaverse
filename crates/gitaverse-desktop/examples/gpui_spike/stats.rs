//! Frame statistics and process memory, printed as `key=value` report lines.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

/// The frame probe a view shares with the driver: the root view marks the start of each draw
/// (`begin`, at the top of `render`) and a zero-size canvas painted last marks its end (`end`).
#[derive(Debug, Default)]
pub(crate) struct Probe {
    start: Cell<Option<Instant>>,
    frames: RefCell<Vec<(Instant, Instant)>>,
}

impl Probe {
    pub(crate) fn begin(&self) {
        if self.start.get().is_none() {
            self.start.set(Some(Instant::now()));
        }
    }

    pub(crate) fn end(&self) {
        let now = Instant::now();
        let start = self.start.take().unwrap_or(now);
        self.frames.borrow_mut().push((start, now));
    }

    /// The frames drawn since the last call.
    pub(crate) fn take(&self) -> Vec<(Instant, Instant)> {
        std::mem::take(&mut *self.frames.borrow_mut())
    }
}

/// Frame timings of one phase.
///
/// - `interval`: time between the ends of two consecutive drawn frames (what the user sees;
///   capped below by the refresh period, 16 ms here).
/// - `work`: CPU time of one draw, from the root view's `render` to the end of the paint pass
///   (render, layout, prepaint and paint; not the GPU submit and present).
#[derive(Debug, Default)]
pub(crate) struct FrameStats {
    intervals: Vec<f64>,
    work: Vec<f64>,
    last_frame: Option<Instant>,
    started: Option<Instant>,
}

impl FrameStats {
    /// The statistics of a probe log.
    pub(crate) fn from_log(log: &[(Instant, Instant)]) -> Self {
        let mut s = Self::default();
        for &(start, end) in log {
            s.frame(end, Some(start), Some(end));
        }
        s
    }

    /// Records a presented frame; `input` is when the input of that frame was dispatched and
    /// `painted` when its paint pass ended.
    pub(crate) fn frame(&mut self, now: Instant, input: Option<Instant>, painted: Option<Instant>) {
        if self.started.is_none() {
            self.started = Some(now);
        }
        if let Some(last) = self.last_frame {
            self.intervals.push(ms(now - last));
        }
        if let (Some(input), Some(painted)) = (input, painted)
            && painted >= input
        {
            self.work.push(ms(painted - input));
        }
        self.last_frame = Some(now);
    }

    /// Frames recorded so far.
    pub(crate) fn frames(&self) -> usize {
        self.intervals.len() + usize::from(self.last_frame.is_some())
    }

    /// The report line of this phase.
    pub(crate) fn report(&self, phase: &str) -> String {
        let elapsed = match (self.started, self.last_frame) {
            (Some(a), Some(b)) => ms(b - a),
            _ => 0.0,
        };
        let fps = if elapsed > 0.0 {
            self.intervals.len() as f64 * 1000.0 / elapsed
        } else {
            0.0
        };
        let over = |limit: f64| self.intervals.iter().filter(|&&v| v > limit).count();
        let mut line = format!(
            "phase={phase} frames={} fps={fps:.1} over16.7ms={} over33ms={}",
            self.frames(),
            over(16.7),
            over(33.4)
        );
        push_summary(&mut line, "interval", &self.intervals);
        push_summary(&mut line, "work", &self.work);
        line
    }
}

fn push_summary(line: &mut String, name: &str, values: &[f64]) {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    let at = |q: f64| -> f64 {
        if v.is_empty() {
            return 0.0;
        }
        let i = ((v.len() - 1) as f64 * q).round() as usize;
        v.get(i).copied().unwrap_or(0.0)
    };
    let _ = write!(
        line,
        " {name}_ms(p50={:.2} p95={:.2} p99={:.2} max={:.2})",
        at(0.5),
        at(0.95),
        at(0.99),
        at(1.0)
    );
}

/// Milliseconds of `d`.
pub(crate) fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Resident memory of this process from `/proc` (Linux): current RSS, peak RSS and PSS, in MB.
pub(crate) fn memory_line(label: &str) -> String {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let rollup = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap_or_default();
    let field = |text: &str, key: &str| -> f64 {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|kb| kb.parse::<f64>().ok())
            .map_or(0.0, |kb| kb / 1024.0)
    };
    format!(
        "memory={label} rss_mb={:.1} peak_rss_mb={:.1} pss_mb={:.1} pss_anon_mb={:.1} pss_file_mb={:.1}",
        field(&status, "VmRSS:"),
        field(&status, "VmHWM:"),
        field(&rollup, "Pss:"),
        field(&rollup, "Pss_Anon:"),
        field(&rollup, "Pss_File:"),
    )
}

/// PSS by mapping (`/proc/self/smaps`), largest first: the shared libraries by file name, the
/// heap, anonymous mappings and GPU device mappings, in MB.
pub(crate) fn pss_breakdown(top: usize) -> String {
    let smaps = std::fs::read_to_string("/proc/self/smaps").unwrap_or_default();
    let mut by_name: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    let mut current = String::new();
    for line in smaps.lines() {
        let mut parts = line.split_whitespace();
        let first = parts.next().unwrap_or("");
        if first.contains('-') && first.chars().next().is_some_and(|c| c.is_ascii_hexdigit()) {
            // A mapping header: address perms offset dev inode [path].
            let path = line.split_whitespace().nth(5).unwrap_or("[anon]");
            current = if path.starts_with('/') && !path.starts_with("/dev/") {
                path.rsplit('/').next().unwrap_or(path).to_owned()
            } else {
                path.to_owned()
            };
        } else if first == "Pss:" {
            let kb: f64 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
            *by_name.entry(current.clone()).or_default() += kb / 1024.0;
        }
    }
    let mut all: Vec<(String, f64)> = by_name.into_iter().collect();
    all.sort_by(|a, b| b.1.total_cmp(&a.1));
    let parts: Vec<String> = all
        .iter()
        .take(top)
        .map(|(n, mb)| format!("{n}={mb:.1}"))
        .collect();
    format!("pss_top_mb {}", parts.join(" "))
}

/// Which graphics drivers this process mapped and which GPU device files it holds open: tells
/// a software rasterizer (`lvp` = lavapipe, `swrast`/`gallium` = llvmpipe) from a GPU driver.
pub(crate) fn gpu_line() -> String {
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    let mut libs: Vec<&str> = maps
        .lines()
        .filter_map(|l| l.rsplit('/').next())
        .filter(|name| {
            [
                "vulkan_", "nvidia", "GLX", "EGL", "gallium", "swrast", "dri.so", "lvp",
            ]
            .iter()
            .any(|k| name.contains(k))
        })
        .collect();
    libs.sort_unstable();
    libs.dedup();
    let mut devices: Vec<String> = std::fs::read_dir("/proc/self/fd")
        .map(|dir| {
            dir.filter_map(|e| std::fs::read_link(e.ok()?.path()).ok())
                .map(|p| p.to_string_lossy().into_owned())
                .filter(|p| p.starts_with("/dev/dri") || p.starts_with("/dev/nvidia"))
                .collect()
        })
        .unwrap_or_default();
    devices.sort_unstable();
    devices.dedup();
    format!("gpu libs={} devices={}", libs.join(","), devices.join(","))
}

/// A deterministic pseudo-random sequence (xorshift64*), so every run measures the same work.
#[derive(Debug, Clone)]
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    pub(crate) fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// A value in `0..n` (`n > 0`).
    pub(crate) fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}
