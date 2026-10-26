//! `bench`: runs the benchmarks and compares them with their targets and, optionally, with a
//! saved baseline (replaces `vitest bench` and the "bench baseline comparison" of
//! `packages/tooling`).
//!
//! Benchmarks are `[[bench]]` targets with `harness = false` (stable Rust has no `#[bench]`).
//! The runner calls `cargo bench --bench '*'`, passes every output line through, and collects
//! the lines of the protocol:
//!
//! ```text
//! gitaverse-bench {"name":"graph/100k rows: full layout","iterations":3,"meanNs":...,
//!   "medianNs":...,"minNs":...,"maxNs":...,"targetNs":1500000000,
//!   "metrics":[{"name":"layout bytes","value":3200000,"unit":"B","max":41943040}]}
//! ```
//!
//! (one line; `targetNs` and `metrics` are optional). A benchmark misses its target when its
//! median is above `targetNs` or a metric is above its `max`. With a baseline, a median more than
//! `--tolerance` percent (default 25) above the baseline's is a regression. The protocol types
//! and the reference harness that prints these lines live in `gitaverse_test_support::bench`
//! (re-exported here and in [`harness`]), so bench targets of every crate can use them.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use gitaverse_kernel::{ErrorCode, Result};
use serde::{Deserialize, Serialize};

use crate::{Args, cargo_program, io_error, read_text, usage_error, xtask_error};

pub mod harness;

pub use gitaverse_test_support::bench::{BenchRecord, MARKER, Metric};

/// Default regression tolerance against a baseline, in percent.
pub const DEFAULT_TOLERANCE_PERCENT: f64 = 25.0;

/// The file `--save` writes and `--baseline` reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Results {
    /// Format version, 1.
    pub version: u32,
    /// The records, in run order.
    pub results: Vec<BenchRecord>,
}

/// The protocol line of `record`.
///
/// # Errors
///
/// Only if serialisation fails, which these records do not (`Internal`).
pub fn format_line(record: &BenchRecord) -> Result<String> {
    gitaverse_test_support::bench::format_line(record).map_err(|e| {
        xtask_error(
            ErrorCode::Internal,
            "xtask.bench.serialise",
            format!("cannot serialise a bench record: {e}"),
        )
    })
}

/// The record of a protocol line; `None` for any other line.
///
/// # Errors
///
/// `ParseError` for a protocol line whose JSON is not a record.
pub fn parse_line(line: &str) -> Option<Result<BenchRecord>> {
    let parsed = gitaverse_test_support::bench::parse_line(line)?;
    Some(parsed.map_err(|e| {
        xtask_error(
            ErrorCode::ParseError,
            "xtask.bench.protocol",
            format!("malformed bench line: {e}"),
        )
    }))
}

/// One benchmark compared with its targets and the baseline.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    /// The record.
    pub record: BenchRecord,
    /// The baseline median, when the baseline has the benchmark.
    pub baseline_median_ns: Option<u64>,
    /// Why the benchmark fails (empty when it passes).
    pub problems: Vec<String>,
}

#[expect(
    clippy::cast_precision_loss,
    reason = "nanosecond counts below 2^53 (104 days) are exact; ratios need no more precision"
)]
fn as_f64(ns: u64) -> f64 {
    ns as f64
}

/// A duration in nanoseconds, human-readable (`1.50 s`, `21.3 ms`, `850 ns`).
pub fn format_ns(ns: u64) -> String {
    let f = as_f64(ns);
    if ns >= 1_000_000_000 {
        format!("{:.2} s", f / 1e9)
    } else if ns >= 1_000_000 {
        format!("{:.1} ms", f / 1e6)
    } else if ns >= 1_000 {
        format!("{:.1} µs", f / 1e3)
    } else {
        format!("{ns} ns")
    }
}

/// Compares every record with its targets and, if given, the baseline.
pub fn evaluate(
    records: &[BenchRecord],
    baseline: Option<&Results>,
    tolerance_percent: f64,
) -> Vec<Outcome> {
    let base: BTreeMap<&str, u64> = baseline
        .map(|b| {
            b.results
                .iter()
                .map(|r| (r.name.as_str(), r.median_ns))
                .collect()
        })
        .unwrap_or_default();
    records
        .iter()
        .map(|record| {
            let mut problems = Vec::new();
            if let Some(target) = record.target_ns
                && record.median_ns > target
            {
                problems.push(format!(
                    "median {} is over the target {}",
                    format_ns(record.median_ns),
                    format_ns(target)
                ));
            }
            for m in &record.metrics {
                if let Some(max) = m.max
                    && m.value > max
                {
                    problems.push(format!(
                        "{} {} {} is over the target {max} {}",
                        m.name, m.value, m.unit, m.unit
                    ));
                }
            }
            let baseline_median_ns = base.get(record.name.as_str()).copied();
            if let Some(before) = baseline_median_ns.filter(|b| *b > 0) {
                let ratio = as_f64(record.median_ns) / as_f64(before);
                if ratio > 1.0 + tolerance_percent / 100.0 {
                    problems.push(format!(
                        "median {} is {:.0}% slower than the baseline {}",
                        format_ns(record.median_ns),
                        (ratio - 1.0) * 100.0,
                        format_ns(before)
                    ));
                }
            }
            Outcome {
                record: record.clone(),
                baseline_median_ns,
                problems,
            }
        })
        .collect()
}

/// Prints one line per benchmark and a summary.
///
/// # Errors
///
/// Write errors of `out`.
pub fn write_summary(outcomes: &[Outcome], out: &mut dyn Write) -> std::io::Result<()> {
    writeln!(out, "bench: {} benchmarks", outcomes.len())?;
    if outcomes.is_empty() {
        writeln!(
            out,
            "  no `{}` lines: bench targets that print other output are shown above",
            MARKER.trim_end()
        )?;
    }
    for o in outcomes {
        let r = &o.record;
        let target = r
            .target_ns
            .map(|t| format!(", target {}", format_ns(t)))
            .unwrap_or_default();
        let baseline = o
            .baseline_median_ns
            .map(|b| format!(", baseline {}", format_ns(b)))
            .unwrap_or_default();
        let status = if o.problems.is_empty() { "ok" } else { "FAIL" };
        writeln!(
            out,
            "  {status:<4} {}: median {} (min {}, max {}, {} iterations{target}{baseline})",
            r.name,
            format_ns(r.median_ns),
            format_ns(r.min_ns),
            format_ns(r.max_ns),
            r.iterations
        )?;
        for m in &r.metrics {
            let max = m.max.map(|x| format!(" (max {x})")).unwrap_or_default();
            writeln!(out, "         {}: {} {}{max}", m.name, m.value, m.unit)?;
        }
        for p in &o.problems {
            writeln!(out, "         {p}")?;
        }
    }
    let failed = outcomes.iter().filter(|o| !o.problems.is_empty()).count();
    writeln!(out, "bench: {failed} failed")?;
    Ok(())
}

/// The `cargo bench` invocation: every `[[bench]]` target of `packages` (the workspace when
/// empty), with `filter` passed to each bench binary.
pub fn bench_command(root: &Path, packages: &[String], filter: Option<&str>) -> Command {
    let mut cmd = Command::new(cargo_program());
    cmd.current_dir(root).arg("bench");
    if packages.is_empty() {
        cmd.arg("--workspace");
    }
    for p in packages {
        cmd.args(["-p", p]);
    }
    // Only `[[bench]]` targets: `--benches` would also run every library's test harness.
    cmd.args(["--bench", "*"]);
    if let Some(filter) = filter {
        cmd.args(["--", filter]);
    }
    cmd
}

/// Reads `output` line by line, forwarding every line to `out` and collecting the records.
///
/// # Errors
///
/// `ParseError` for a malformed protocol line, `Io` when reading or writing fails.
pub fn collect(output: impl BufRead, out: &mut dyn Write) -> Result<Vec<BenchRecord>> {
    let mut records = Vec::new();
    for line in output.lines() {
        let line = line.map_err(|e| io_error(&e, "read the bench output"))?;
        writeln!(out, "{line}").map_err(|e| io_error(&e, "write the bench output"))?;
        if let Some(record) = parse_line(&line) {
            records.push(record?);
        }
    }
    Ok(records)
}

fn read_results(path: &Path) -> Result<Results> {
    serde_json::from_str(&read_text(path)?).map_err(|e| {
        xtask_error(
            ErrorCode::ParseError,
            "xtask.bench.baseline",
            format!("{} is not a bench results file: {e}", path.display()),
        )
    })
}

/// `bench [-p <crate>]... [--filter <text>] [--save <file>] [--baseline <file>]
/// [--tolerance <percent>]`.
///
/// # Errors
///
/// `InvalidArgument` for bad options, `Io` when cargo cannot run or a file cannot be read or
/// written, `ParseError` for a malformed protocol line or baseline.
pub fn command(args: &mut Args, root: &Path, out: &mut dyn Write) -> Result<u8> {
    let mut packages = args.options("-p")?;
    packages.extend(args.options("--package")?);
    let filter = args.option("--filter")?;
    let save = args.option("--save")?.map(PathBuf::from);
    let baseline = args
        .option("--baseline")?
        .map(|p| read_results(Path::new(&p)))
        .transpose()?;
    let tolerance = match args.option("--tolerance")? {
        None => DEFAULT_TOLERANCE_PERCENT,
        Some(t) => t
            .parse::<f64>()
            .ok()
            .filter(|t| t.is_finite() && *t >= 0.0)
            .ok_or_else(|| usage_error(&format!("--tolerance {t:?} is not a percentage")))?,
    };
    args.finish()?;

    let mut child = bench_command(root, &packages, filter.as_deref())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| io_error(&e, "run `cargo bench`"))?;
    let records = match child.stdout.take() {
        Some(stdout) => collect(BufReader::new(stdout), out),
        None => Ok(Vec::new()),
    };
    let status = child
        .wait()
        .map_err(|e| io_error(&e, "wait for `cargo bench`"))?;
    let records = records?;

    let outcomes = evaluate(&records, baseline.as_ref(), tolerance);
    write_summary(&outcomes, out).map_err(|e| io_error(&e, "write the summary"))?;
    if let Some(path) = save {
        let results = Results {
            version: 1,
            results: records,
        };
        let text = serde_json::to_string_pretty(&results).map_err(|e| {
            xtask_error(
                ErrorCode::Internal,
                "xtask.bench.serialise",
                format!("cannot serialise the results: {e}"),
            )
        })?;
        std::fs::write(&path, format!("{text}\n")).map_err(|e| {
            io_error(&e, "write the bench results").with_path(path.display().to_string())
        })?;
    }
    let failed = !status.success() || outcomes.iter().any(|o| !o.problems.is_empty());
    Ok(u8::from(failed))
}

#[cfg(test)]
mod tests;
