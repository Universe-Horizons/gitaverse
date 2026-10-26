//! The bench protocol and its reference harness (wave 2; replaces `vitest bench`).
//!
//! Benchmarks are `[[bench]]` targets with `harness = false` (stable Rust has no `#[bench]`).
//! Each benchmark prints one protocol line, which `cargo xtask bench` collects and compares
//! with its targets and an optional baseline:
//!
//! ```text
//! gitaverse-bench {"name":"graph/100k rows: full layout","iterations":3,"meanNs":...,
//!   "medianNs":...,"minNs":...,"maxNs":...,"targetNs":1500000000,
//!   "metrics":[{"name":"layout bytes","value":3200000,"unit":"B","max":41943040}]}
//! ```
//!
//! (one line; `targetNs` and `metrics` are optional). A benchmark misses its target when its
//! median is above `targetNs` or a metric is above its `max`. The protocol types and the
//! harness live here, in the crate every other crate may use as a dev-dependency, so bench
//! targets of any crate (pure ones included) can print the lines without depending on the
//! `gitaverse-xtask` tool, which reads them.

use std::hint::black_box;
use std::io::Write;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// The prefix of a protocol line.
pub const MARKER: &str = "gitaverse-bench ";

/// A measured quantity other than time (memory, rows, ...), with an optional upper bound.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Metric {
    /// What was measured.
    pub name: String,
    /// The value.
    pub value: f64,
    /// Its unit (`B`, `rows`, ...).
    #[serde(default)]
    pub unit: String,
    /// The target: the value must not exceed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

/// The result of one benchmark.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchRecord {
    /// Unique name, `<crate area>/<description>`.
    pub name: String,
    /// Measured iterations (warm-up excluded).
    pub iterations: u32,
    /// Mean time per iteration.
    pub mean_ns: u64,
    /// Median time per iteration.
    pub median_ns: u64,
    /// Fastest iteration.
    pub min_ns: u64,
    /// Slowest iteration.
    pub max_ns: u64,
    /// The time target: the median must not exceed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_ns: Option<u64>,
    /// Other measurements.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metrics: Vec<Metric>,
}

/// The protocol line of `record`.
///
/// # Errors
///
/// Only if serialisation fails, which these records do not.
pub fn format_line(record: &BenchRecord) -> serde_json::Result<String> {
    serde_json::to_string(record).map(|json| format!("{MARKER}{json}"))
}

/// The record of a protocol line; `None` for any other line.
///
/// # Errors
///
/// A protocol line whose JSON is not a record.
pub fn parse_line(line: &str) -> Option<serde_json::Result<BenchRecord>> {
    let json = line.trim_end().strip_prefix(MARKER)?;
    Some(serde_json::from_str(json))
}

/// One benchmark: a name, iteration counts and targets.
#[derive(Debug, Clone, PartialEq)]
pub struct Bench {
    name: String,
    iterations: u32,
    warmup: u32,
    target: Option<Duration>,
    metrics: Vec<Metric>,
}

fn nanos(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

impl Bench {
    /// A benchmark with 10 iterations, 1 warm-up and no target.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            iterations: 10,
            warmup: 1,
            target: None,
            metrics: Vec::new(),
        }
    }

    /// Measured iterations (at least 1).
    #[must_use]
    pub fn iterations(mut self, n: u32) -> Self {
        self.iterations = n.max(1);
        self
    }

    /// Warm-up iterations, not measured.
    #[must_use]
    pub fn warmup(mut self, n: u32) -> Self {
        self.warmup = n;
        self
    }

    /// The time target for the median iteration.
    #[must_use]
    pub fn target(mut self, target: Duration) -> Self {
        self.target = Some(target);
        self
    }

    /// Adds a measurement (memory, rows, ...) with an optional upper bound.
    #[must_use]
    pub fn metric(mut self, name: &str, value: f64, unit: &str, max: Option<f64>) -> Self {
        self.metrics.push(Metric {
            name: name.to_owned(),
            value,
            unit: unit.to_owned(),
            max,
        });
        self
    }

    /// Runs the warm-up and the measured iterations of `f` and returns the record.
    pub fn measure<T>(&self, mut f: impl FnMut() -> T) -> BenchRecord {
        for _ in 0..self.warmup {
            black_box(f());
        }
        let samples: Vec<Duration> = (0..self.iterations)
            .map(|_| {
                let start = Instant::now();
                black_box(f());
                start.elapsed()
            })
            .collect();
        self.record(&samples)
    }

    /// The record of samples measured by the caller (for example the latency of a first
    /// streamed batch, which only the caller can observe), with this benchmark's name, target
    /// and metrics. `iterations` is the number of samples.
    pub fn record(&self, samples: &[Duration]) -> BenchRecord {
        let mut times: Vec<u64> = samples.iter().map(|d| nanos(*d)).collect();
        times.sort_unstable();
        let count = times.len().max(1);
        let total: u128 = times.iter().map(|t| u128::from(*t)).sum();
        let mean = u64::try_from(total / count as u128).unwrap_or(u64::MAX);
        let median = match times.len() {
            0 => 0,
            n if n % 2 == 1 => times[n / 2],
            // Midpoint of the two middle samples (sorted, so `hi >= lo`); halving each one first
            // could round below the smallest sample.
            n => {
                let (lo, hi) = (times[n / 2 - 1], times[n / 2]);
                lo + (hi - lo) / 2
            }
        };
        BenchRecord {
            name: self.name.clone(),
            iterations: u32::try_from(times.len()).unwrap_or(u32::MAX),
            mean_ns: mean,
            median_ns: median,
            min_ns: times.first().copied().unwrap_or(0),
            max_ns: times.last().copied().unwrap_or(0),
            target_ns: self.target.map(nanos),
            metrics: self.metrics.clone(),
        }
    }

    /// Writes the protocol line of `record` to `out`.
    ///
    /// # Errors
    ///
    /// Write errors of `out`.
    pub fn emit(out: &mut impl Write, record: &BenchRecord) -> std::io::Result<()> {
        let line = format_line(record).map_err(std::io::Error::other)?;
        writeln!(out, "{line}")
    }

    /// Measures `f` and writes the protocol line to `out`.
    ///
    /// # Errors
    ///
    /// Write errors of `out`.
    pub fn run<T>(
        &self,
        out: &mut impl Write,
        f: impl FnMut() -> T,
    ) -> std::io::Result<BenchRecord> {
        let record = self.measure(f);
        Self::emit(out, &record)?;
        Ok(record)
    }
}

/// True when a benchmark named `name` should run: no filter among `args` (the bench binary's
/// arguments after the program name; cargo adds `--bench`), or `name` contains it.
pub fn selected(name: &str, args: &[String]) -> bool {
    args.iter()
        .filter(|a| !a.starts_with('-'))
        .all(|filter| name.contains(filter.as_str()))
}

/// The bench binary's arguments after the program name (the filter `cargo xtask bench
/// --filter` passes, and the `--bench` flag cargo adds), for [`selected`].
pub fn args() -> Vec<String> {
    std::env::args().skip(1).collect()
}

/// The resident set size of this process in bytes (`VmRSS` of `/proc/self/status`), on Linux;
/// `None` elsewhere or when it cannot be read. Benchmarks sample it to report memory growth.
pub fn resident_bytes() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib * 1024)
}
