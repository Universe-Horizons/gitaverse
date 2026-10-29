//! `mutants`: mutation testing with `cargo mutants` over the scope of ADR-0003 (the retired
//! `mutation.yml` workflow, docs/infrastructure/ci-cd.md), with a minimum score per crate.
//!
//! For each crate of [`SCOPE`] (or of `--package`), the task runs
//!
//! ```text
//! cargo mutants --package <crate> --test-workspace=false --no-shuffle --jobs 2
//!   --output target/mutants/<crate>
//! ```
//!
//! so each crate's mutants are tested with that crate's own tests, then reads
//! `target/mutants/<crate>/mutants.out/outcomes.json`. The score is
//! `(caught + timeout) * 100 / (caught + timeout + missed)`, rounded down (100 with no mutants):
//! timeouts count as caught, as Stryker counted them for the retired TypeScript tree, and
//! unviable mutants (that do not compile) are left out. A crate fails below its minimum, or when
//! `cargo mutants` fails for another reason than missed (exit 2) or timed-out (exit 3) mutants,
//! such as the unmutated tests failing (exit 4). `cargo-mutants` must be installed
//! (`cargo install --locked cargo-mutants`).
//!
//! Some mutants make a test allocate without limit (in `gitaverse-graph`, `SlotTable::needs_growth`
//! returning `true` doubles the table on every insert). So each crate runs in a transient systemd
//! scope, `systemd-run --user --scope -p MemoryMax=<n>G -p MemorySwapMax=0 -p OOMPolicy=continue`:
//! the kernel stops only the runaway test (which counts as caught) and the run goes on, instead of
//! the machine running out of memory and the kernel stopping an unrelated application.
//! `--memory-max 0` runs without the cap; without `systemd-run --user` the task warns and runs
//! uncapped.
//!
//! The cap also covers the builds, so each mutant's build gets `CARGO_BUILD_JOBS=2`
//! ([`BUILD_JOBS`]): with `--jobs 2` at most four `rustc` processes run at once, well under the
//! cap. If the cap still stops a `rustc`, cargo-mutants records that mutant as unviable, and an
//! unviable mutant is left out of the score, so the score could rise unseen. The task therefore
//! reads the log of every unviable mutant and fails the crate when a build was killed
//! (`SIGKILL`), asking for fewer jobs or a higher cap.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use gitaverse_kernel::{ErrorCode, Result};
use serde::Deserialize;

use crate::{Args, cargo_program, io_error, read_text, usage_error, xtask_error};

/// The crates under mutation testing and their minimum scores, in percent: the parsers, the
/// patch and graph algebra, the kernel and the command pipeline.
pub const SCOPE: &[(&str, u8)] = &[
    ("gitaverse-git-parsers", 80),
    ("gitaverse-patch", 80),
    ("gitaverse-graph", 75),
    ("gitaverse-kernel", 80),
    ("gitaverse-app-commands", 75),
];

/// Parallel `cargo mutants` jobs when `--jobs` is not given (each job builds its own copy of the
/// tree, so more jobs need more disk).
pub const DEFAULT_JOBS: u32 = 2;

/// Cargo build jobs of each mutant's build (`CARGO_BUILD_JOBS`), so the builds of the parallel
/// mutants stay well under the memory cap.
pub const BUILD_JOBS: u32 = 2;

/// The memory cap of one crate's run, in GiB, when `--memory-max` is not given.
pub const DEFAULT_MEMORY_MAX_GIB: u32 = 12;

/// The mutant counts of one run (the totals of `outcomes.json`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct Counts {
    /// Mutants a test caught.
    pub caught: u64,
    /// Mutants no test caught.
    pub missed: u64,
    /// Mutants whose tests timed out.
    pub timeout: u64,
    /// Mutants that do not compile (not scored).
    #[serde(default)]
    pub unviable: u64,
}

impl Counts {
    /// The mutation score in percent, rounded down; timeouts count as caught, unviable mutants
    /// are left out, and no scored mutant is a score of 100.
    pub fn score(self) -> u64 {
        let total = self.caught + self.missed + self.timeout;
        ((self.caught + self.timeout) * 100)
            .checked_div(total)
            .unwrap_or(100)
    }
}

/// The counts of a `mutants.out/outcomes.json`.
///
/// # Errors
///
/// `ParseError` when `json` has no `caught`, `missed` and `timeout` totals.
pub fn parse_outcomes(json: &str) -> Result<Counts> {
    serde_json::from_str(json).map_err(|e| {
        xtask_error(
            ErrorCode::ParseError,
            "xtask.mutants.outcomes",
            format!("outcomes.json is not a cargo-mutants outcome file: {e}"),
        )
    })
}

/// The log paths (relative to `mutants.out/`) of the unviable mutants of a
/// `mutants.out/outcomes.json`.
///
/// # Errors
///
/// `ParseError` when `json` has no `outcomes` list.
pub fn unviable_logs(json: &str) -> Result<Vec<String>> {
    #[derive(Deserialize)]
    struct Outcome {
        summary: String,
        log_path: Option<String>,
    }
    #[derive(Deserialize)]
    struct Outcomes {
        outcomes: Vec<Outcome>,
    }
    let parsed: Outcomes = serde_json::from_str(json).map_err(|e| {
        xtask_error(
            ErrorCode::ParseError,
            "xtask.mutants.outcomes",
            format!("outcomes.json has no outcome list: {e}"),
        )
    })?;
    Ok(parsed
        .outcomes
        .into_iter()
        .filter(|o| o.summary == "Unviable")
        .filter_map(|o| o.log_path)
        .collect())
}

/// Whether a mutant's log shows a build process killed by a signal (cargo reports a `rustc`
/// the memory cap stopped as `(signal: 9, SIGKILL: kill)`) rather than a compile error.
pub fn build_was_killed(log: &str) -> bool {
    log.contains("SIGKILL")
}

/// The output directory of `krate` (`cargo mutants` writes `mutants.out/` inside it).
pub fn output_dir(root: &Path, krate: &str) -> PathBuf {
    root.join("target").join("mutants").join(krate)
}

/// The `cargo mutants` invocation for `krate`, inside a systemd scope capped at
/// `memory_max_gib` GiB when that is given.
pub fn mutants_command(
    root: &Path,
    krate: &str,
    jobs: u32,
    memory_max_gib: Option<u32>,
) -> Command {
    let mut cmd = match memory_max_gib {
        None => Command::new(cargo_program()),
        Some(gib) => {
            let mut cmd = Command::new("systemd-run");
            cmd.args(["--user", "--scope", "--quiet", "-p"])
                .arg(format!("MemoryMax={gib}G"))
                .args(["-p", "MemorySwapMax=0", "-p", "OOMPolicy=continue", "--"])
                .arg(cargo_program());
            cmd
        }
    };
    cmd.current_dir(root)
        .env("CARGO_BUILD_JOBS", BUILD_JOBS.to_string())
        .args([
            "mutants",
            "--package",
            krate,
            "--test-workspace=false",
            "--no-shuffle",
            "--jobs",
        ])
        .arg(jobs.to_string())
        .arg("--output")
        .arg(output_dir(root, krate));
    cmd
}

/// Whether this machine can run a command in a transient user scope (`systemd-run --user`).
fn scope_available() -> bool {
    Command::new("systemd-run")
        .args(["--user", "--scope", "--quiet", "true"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// The crates to run: all of [`SCOPE`] when `packages` is empty.
///
/// # Errors
///
/// `InvalidArgument` for a package outside the scope.
pub fn select(packages: &[String]) -> Result<Vec<(&'static str, u8)>> {
    if packages.is_empty() {
        return Ok(SCOPE.to_vec());
    }
    packages
        .iter()
        .map(|p| {
            SCOPE
                .iter()
                .find(|(krate, _)| krate == p)
                .copied()
                .ok_or_else(|| {
                    let scope: Vec<&str> = SCOPE.iter().map(|(k, _)| *k).collect();
                    usage_error(&format!(
                        "{p} is not under mutation testing (the scope is {})",
                        scope.join(", ")
                    ))
                })
        })
        .collect()
}

/// The line reporting one crate's score.
pub fn score_line(krate: &str, counts: Counts, min: u8) -> String {
    let status = if counts.score() >= u64::from(min) {
        "ok"
    } else {
        "FAIL"
    };
    format!(
        "  {status:<4} {krate}: caught {}, timeout {}, missed {}, unviable {}: score {}% \
         (minimum {min}%)",
        counts.caught,
        counts.timeout,
        counts.missed,
        counts.unviable,
        counts.score()
    )
}

/// Runs one crate; its report line and whether it passed.
fn run_crate(
    root: &Path,
    krate: &str,
    min: u8,
    jobs: u32,
    memory_max_gib: Option<u32>,
) -> Result<(String, bool)> {
    let status = mutants_command(root, krate, jobs, memory_max_gib)
        .status()
        .map_err(|e| io_error(&e, "run `cargo mutants` (is cargo-mutants installed?)"))?;
    // 2: some mutants were missed, 3: some timed out; the score decides.
    match status.code() {
        Some(0 | 2 | 3) => {}
        code => {
            let code = code.map_or_else(|| "a signal".to_owned(), |c| format!("exit {c}"));
            return Ok((
                format!("  FAIL {krate}: cargo mutants failed ({code})"),
                false,
            ));
        }
    }
    let outcomes = output_dir(root, krate)
        .join("mutants.out")
        .join("outcomes.json");
    let json = read_text(&outcomes)?;
    let counts = parse_outcomes(&json)?;
    let mut killed = 0;
    for log in unviable_logs(&json)? {
        let path = output_dir(root, krate).join("mutants.out").join(log);
        // A missing log is not evidence of a kill; the score line still shows the count.
        if std::fs::read_to_string(&path).is_ok_and(|text| build_was_killed(&text)) {
            killed += 1;
        }
    }
    if killed > 0 {
        return Ok((
            format!(
                "  FAIL {krate}: {killed} unviable mutants were builds killed by the memory cap \
                 (SIGKILL), which the score would leave out; run with fewer --jobs or a higher \
                 --memory-max"
            ),
            false,
        ));
    }
    Ok((
        score_line(krate, counts, min),
        counts.score() >= u64::from(min),
    ))
}

/// `mutants [--package <crate>]... [--jobs <n>] [--memory-max <GiB>] [--list]`.
///
/// # Errors
///
/// `InvalidArgument` for bad options or a crate outside the scope, `Io` when cargo cannot run or
/// `outcomes.json` cannot be read, `ParseError` for a malformed `outcomes.json`.
pub fn command(args: &mut Args, root: &Path, out: &mut dyn Write) -> Result<u8> {
    let mut packages = args.options("-p")?;
    packages.extend(args.options("--package")?);
    let jobs = match args.option("--jobs")? {
        None => DEFAULT_JOBS,
        Some(j) => j
            .parse::<u32>()
            .ok()
            .filter(|j| *j > 0)
            .ok_or_else(|| usage_error(&format!("--jobs {j:?} is not a positive number")))?,
    };
    let memory_max = match args.option("--memory-max")? {
        None => DEFAULT_MEMORY_MAX_GIB,
        Some(m) => m.parse::<u32>().map_err(|_| {
            usage_error(&format!("--memory-max {m:?} is not a whole number of GiB"))
        })?,
    };
    let list = args.flag("--list");
    args.finish()?;
    let selected = select(&packages)?;
    if list {
        for (krate, min) in &selected {
            writeln!(out, "{krate} {min}").map_err(|e| io_error(&e, "write the list"))?;
        }
        return Ok(0);
    }

    let cap = (memory_max > 0).then_some(memory_max);
    let cap = match cap {
        Some(_) if !scope_available() => {
            writeln!(
                out,
                "mutants: warning: `systemd-run --user` is not available, so the runs have no \
                 memory cap; a mutant that allocates without limit can exhaust the memory"
            )
            .map_err(|e| io_error(&e, "write the report"))?;
            None
        }
        cap => cap,
    };
    let mut lines = Vec::new();
    for (krate, min) in &selected {
        writeln!(out, "==> cargo mutants --package {krate} (minimum {min}%)")
            .and_then(|()| out.flush())
            .map_err(|e| io_error(&e, "write the report"))?;
        lines.push(run_crate(root, krate, *min, jobs, cap)?);
    }
    let failed = lines.iter().filter(|(_, ok)| !ok).count();
    let write = |out: &mut dyn Write| -> std::io::Result<()> {
        writeln!(out, "mutants: {} crates", lines.len())?;
        for (line, _) in &lines {
            writeln!(out, "{line}")?;
        }
        writeln!(out, "mutants: {failed} failed")
    };
    write(out).map_err(|e| io_error(&e, "write the summary"))?;
    Ok(u8::from(failed > 0))
}

#[cfg(test)]
mod tests;
