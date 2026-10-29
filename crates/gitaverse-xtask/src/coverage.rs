//! `coverage`: line coverage per crate with `cargo llvm-cov`, against the thresholds of
//! ADR-0003 (the gate of the retired `rust-coverage` CI job, docs/infrastructure/ci-cd.md).
//!
//! The task runs, from the repository root:
//!
//! 1. `cargo llvm-cov --workspace --all-features --no-report --no-fail-fast`, which runs every
//!    test with instrumentation (`--report-only` skips it and reuses the last run's profiles);
//! 2. `cargo llvm-cov report --json --summary-only --ignore-filename-regex <IGNORE>`, whose
//!    per-file line counts it sums per crate (`crates/<crate>/`);
//!
//! and fails when a crate of [`THRESHOLDS`] is below its minimum, has no measured lines, or the
//! test run failed. Test-only modules are left out of the measured code ([`IGNORE`]). Branch
//! coverage needs a nightly toolchain and is not measured. `cargo-llvm-cov` must be installed
//! (`cargo install --locked cargo-llvm-cov`, with `rustup component add llvm-tools`).

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use gitaverse_kernel::{ErrorCode, Result};
use serde::Deserialize;

use crate::{Args, cargo_program, io_error, xtask_error};

/// Files left out of the measured code: test modules (`tests.rs`, `*_tests.rs`, `props.rs`),
/// fixtures, test support, the engine stub and the test-support crate.
pub const IGNORE: &str = r"(^|/)(tests|props|fixtures|test_[a-z_]+|[a-z_]+_tests|compile_checks)\.rs$|/(fixtures|test_support)/|/engine/stub\.rs$|gitaverse-test-support/";

/// The minimum line coverage of each gated crate, in percent (ADR-0003; rust-port-plan.md §5).
///
/// 95 for the kernel, domain, ports and parsers group; 85 for git-exec, the wave-2 engine
/// crates and the wave-3 adapters; 90 for the wave-4 application modules, the wave-5 API crates
/// and the host; 85 for the CLI; 90 for the wave-6 view model and backend; 70 for the GPUI
/// crates, whose window code the view tests and the smoke run check. The facade
/// `gitaverse-application` holds only re-exports and the test crates are not gated.
pub const THRESHOLDS: &[(&str, u8)] = &[
    ("gitaverse-kernel", 95),
    ("gitaverse-domain", 95),
    ("gitaverse-patch", 95),
    ("gitaverse-graph", 95),
    ("gitaverse-ports", 95),
    ("gitaverse-git-parsers", 95),
    ("gitaverse-git-exec", 85),
    ("gitaverse-git-read", 85),
    ("gitaverse-git-write", 85),
    ("gitaverse-git-remote", 85),
    ("gitaverse-git-rewrite", 85),
    ("gitaverse-git-blame", 85),
    ("gitaverse-hosting-common", 85),
    ("gitaverse-adapter-os", 85),
    ("gitaverse-adapter-gpg", 85),
    ("gitaverse-adapter-credentials", 85),
    ("gitaverse-adapter-pty", 85),
    ("gitaverse-adapter-git-bundled", 85),
    ("gitaverse-adapter-hosting-github", 85),
    ("gitaverse-adapter-hosting-gitlab", 85),
    ("gitaverse-adapter-hosting-bitbucket-cloud", 85),
    ("gitaverse-adapter-hosting-bitbucket-dc", 85),
    ("gitaverse-adapter-hosting-azure", 85),
    ("gitaverse-adapter-hosting-gitea", 85),
    ("gitaverse-app-session", 90),
    ("gitaverse-app-appstate", 90),
    ("gitaverse-app-commands", 90),
    ("gitaverse-app-queries", 90),
    ("gitaverse-app-settings", 90),
    ("gitaverse-app-terminal", 90),
    ("gitaverse-app-local", 90),
    ("gitaverse-app-signing", 90),
    ("gitaverse-app-maintenance", 90),
    ("gitaverse-app-search", 90),
    ("gitaverse-app-remote", 90),
    ("gitaverse-app-rewrite", 90),
    ("gitaverse-app-files", 90),
    ("gitaverse-app-integrations", 90),
    ("gitaverse-app-workspaces", 90),
    ("gitaverse-api", 90),
    ("gitaverse-api-local", 90),
    ("gitaverse-api-remote", 90),
    ("gitaverse-api-rewrite", 90),
    ("gitaverse-api-hosting", 90),
    ("gitaverse-api-productivity", 90),
    ("gitaverse-host", 90),
    ("gitaverse-cli", 85),
    ("gitaverse-ui-model", 90),
    ("gitaverse-ui-repo", 90),
    ("gitaverse-ui-theme", 70),
    ("gitaverse-ui-graph", 70),
    ("gitaverse-ui-panels", 70),
    ("gitaverse-ui-diff", 70),
    ("gitaverse-ui-overlays", 70),
    ("gitaverse-desktop", 70),
];

/// Covered and measured lines.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Lines {
    /// Lines executed at least once.
    pub covered: u64,
    /// Lines with code.
    pub count: u64,
}

impl Lines {
    /// The covered share in percent (100 with no lines).
    #[expect(
        clippy::cast_precision_loss,
        reason = "line counts are far below 2^53, where u64 to f64 is exact"
    )]
    pub fn percent(self) -> f64 {
        if self.count == 0 {
            100.0
        } else {
            self.covered as f64 * 100.0 / self.count as f64
        }
    }
}

#[derive(Deserialize)]
struct Export {
    data: Vec<ExportData>,
}

#[derive(Deserialize)]
struct ExportData {
    files: Vec<ExportFile>,
}

#[derive(Deserialize)]
struct ExportFile {
    filename: String,
    summary: ExportSummary,
}

#[derive(Deserialize)]
struct ExportSummary {
    lines: ExportLines,
}

#[derive(Deserialize)]
struct ExportLines {
    count: u64,
    covered: u64,
}

/// The line counts per crate of an `llvm-cov` JSON export (`cargo llvm-cov report --json`):
/// every file under `<root>/crates/<crate>/` counts for `<crate>`; other files are ignored.
///
/// # Errors
///
/// `ParseError` when `json` is not an `llvm-cov` export.
pub fn lines_per_crate(json: &str, root: &Path) -> Result<BTreeMap<String, Lines>> {
    let export: Export = serde_json::from_str(json).map_err(|e| {
        xtask_error(
            ErrorCode::ParseError,
            "xtask.coverage.export",
            format!("the llvm-cov report is not a JSON export: {e}"),
        )
    })?;
    let crates = root.join("crates");
    let mut totals = BTreeMap::<String, Lines>::new();
    for file in export.data.iter().flat_map(|d| &d.files) {
        let Ok(relative) = Path::new(&file.filename).strip_prefix(&crates) else {
            continue;
        };
        let Some(name) = relative.components().next() else {
            continue;
        };
        let entry = totals
            .entry(name.as_os_str().to_string_lossy().into_owned())
            .or_default();
        entry.covered += file.summary.lines.covered;
        entry.count += file.summary.lines.count;
    }
    Ok(totals)
}

/// One gated crate against its threshold.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    /// The crate.
    pub krate: &'static str,
    /// The minimum, in percent.
    pub min: u8,
    /// Its lines; `None` when the report has no file of the crate.
    pub lines: Option<Lines>,
}

impl Outcome {
    /// True when the crate has measured lines and meets its minimum.
    pub fn passed(&self) -> bool {
        self.lines
            .is_some_and(|l| l.count > 0 && l.percent() >= f64::from(self.min))
    }
}

/// Every crate of `thresholds` against the measured `lines`.
pub fn evaluate(
    thresholds: &[(&'static str, u8)],
    lines: &BTreeMap<String, Lines>,
) -> Vec<Outcome> {
    thresholds
        .iter()
        .map(|&(krate, min)| Outcome {
            krate,
            min,
            lines: lines.get(krate).copied(),
        })
        .collect()
}

/// Prints one line per gated crate and a summary.
///
/// # Errors
///
/// Write errors of `out`.
pub fn write_summary(outcomes: &[Outcome], out: &mut dyn Write) -> std::io::Result<()> {
    writeln!(out, "coverage: {} crates", outcomes.len())?;
    for o in outcomes {
        let status = if o.passed() { "ok" } else { "FAIL" };
        match o.lines {
            Some(l) if l.count > 0 => writeln!(
                out,
                "  {status:<4} {}: {:.2}% lines ({}/{}), minimum {}%",
                o.krate,
                l.percent(),
                l.covered,
                l.count,
                o.min
            )?,
            _ => writeln!(
                out,
                "  {status:<4} {}: no measured lines, minimum {}%",
                o.krate, o.min
            )?,
        }
    }
    let failed = outcomes.iter().filter(|o| !o.passed()).count();
    writeln!(out, "coverage: {failed} failed")?;
    Ok(())
}

/// The instrumented test run.
pub fn test_command(root: &Path) -> Command {
    let mut cmd = Command::new(cargo_program());
    cmd.current_dir(root).args([
        "llvm-cov",
        "--workspace",
        "--all-features",
        "--no-report",
        "--no-fail-fast",
    ]);
    cmd
}

/// The JSON summary of the last instrumented run.
pub fn report_command(root: &Path) -> Command {
    let mut cmd = Command::new(cargo_program());
    cmd.current_dir(root).args([
        "llvm-cov",
        "report",
        "--json",
        "--summary-only",
        "--ignore-filename-regex",
        IGNORE,
    ]);
    cmd
}

/// `coverage [--report-only] [--list]`.
///
/// # Errors
///
/// `InvalidArgument` for bad options, `Io` when cargo cannot run or `cargo llvm-cov report`
/// fails, `ParseError` for a report that is not an `llvm-cov` export.
pub fn command(args: &mut Args, root: &Path, out: &mut dyn Write) -> Result<u8> {
    let report_only = args.flag("--report-only");
    let list = args.flag("--list");
    args.finish()?;
    if list {
        for (krate, min) in THRESHOLDS {
            writeln!(out, "{krate} {min}").map_err(|e| io_error(&e, "write the list"))?;
        }
        return Ok(0);
    }

    let tests_passed = if report_only {
        true
    } else {
        out.flush().map_err(|e| io_error(&e, "write the report"))?;
        test_command(root)
            .status()
            .map_err(|e| io_error(&e, "run `cargo llvm-cov` (is cargo-llvm-cov installed?)"))?
            .success()
    };
    let report = report_command(root)
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| io_error(&e, "run `cargo llvm-cov report`"))?;
    if !report.status.success() {
        return Err(xtask_error(
            ErrorCode::Io,
            "xtask.coverage.report",
            "`cargo llvm-cov report` failed (no profile data? run without --report-only)"
                .to_owned(),
        ));
    }
    let lines = lines_per_crate(&String::from_utf8_lossy(&report.stdout), root)?;
    let outcomes = evaluate(THRESHOLDS, &lines);
    write_summary(&outcomes, out).map_err(|e| io_error(&e, "write the summary"))?;
    if !tests_passed {
        writeln!(out, "coverage: the instrumented test run failed")
            .map_err(|e| io_error(&e, "write the summary"))?;
    }
    Ok(u8::from(
        !tests_passed || outcomes.iter().any(|o| !o.passed()),
    ))
}

#[cfg(test)]
mod tests;
