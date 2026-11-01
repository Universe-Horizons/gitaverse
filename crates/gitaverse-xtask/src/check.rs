//! `check`: the whole workspace gate in one command, the counterpart of the retired
//! `npm run check` and `npm run rust:check` scripts and of the retired CI job `rust`
//! (docs/infrastructure/ci-cd.md lists the whole local gate).
//!
//! The steps, in order, stopping at the first failure (`--keep-going` runs them all):
//!
//! 1. `cargo fmt --all --check` (`--fix`: `cargo fmt --all`, which rewrites the files);
//! 2. `cargo clippy --workspace --all-targets --all-features -- -D warnings`;
//! 3. `check-crate-graph --strict` (in process);
//! 4. `check-traceability --strict` (in process);
//! 5. `check-docs` (in process);
//! 6. `check-test-egress` (in process);
//! 7. `cargo test --workspace --all-features`, which runs every test, the real-git, process,
//!    socket and pty integration and end-to-end tests included (`--no-test` skips it; the
//!    arguments after `--` are appended to that `cargo test` command line, so
//!    `-- --no-fail-fast` is a cargo option and `-- -- --nocapture` reaches the test binaries).
//!
//! The cargo steps inherit the terminal; the in-process checks write their reports to the
//! task's output.

use std::io::Write;
use std::path::Path;
use std::process::Command;

use gitaverse_kernel::Result;

use crate::{Args, cargo_program, crate_graph, docs, io_error, test_egress, traceability};

/// One step of the gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// A cargo command, with its arguments.
    Cargo(Vec<String>),
    /// An xtask check run in process, with its arguments.
    Task(&'static str, Vec<String>),
}

impl Step {
    /// The command line shown before the step runs.
    pub fn display(&self) -> String {
        match self {
            Self::Cargo(args) => format!("cargo {}", args.join(" ")),
            Self::Task(name, args) if args.is_empty() => format!("cargo xtask {name}"),
            Self::Task(name, args) => format!("cargo xtask {name} {}", args.join(" ")),
        }
    }
}

/// What the gate runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// `cargo fmt --all` instead of `--check`.
    pub fix: bool,
    /// Skip `cargo test`.
    pub no_test: bool,
    /// Extra arguments appended to the `cargo test` command line (the task's arguments after
    /// `--`).
    pub test_args: Vec<String>,
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

/// The steps of the gate, in order.
pub fn steps(options: &Options) -> Vec<Step> {
    let fmt = if options.fix {
        strings(&["fmt", "--all"])
    } else {
        strings(&["fmt", "--all", "--check"])
    };
    let mut steps = vec![
        Step::Cargo(fmt),
        Step::Cargo(strings(&[
            "clippy",
            "--workspace",
            "--all-targets",
            "--all-features",
            "--",
            "-D",
            "warnings",
        ])),
        Step::Task("check-crate-graph", strings(&["--strict"])),
        Step::Task("check-traceability", strings(&["--strict"])),
        Step::Task("check-docs", Vec::new()),
        Step::Task("check-test-egress", Vec::new()),
    ];
    if !options.no_test {
        let mut test = strings(&["test", "--workspace", "--all-features"]);
        test.extend(options.test_args.iter().cloned());
        steps.push(Step::Cargo(test));
    }
    steps
}

/// Runs one step; its exit code (0 success).
fn run_step(step: &Step, root: &Path, out: &mut dyn Write) -> Result<u8> {
    match step {
        Step::Cargo(args) => {
            out.flush().map_err(|e| io_error(&e, "write the report"))?;
            let status = Command::new(cargo_program())
                .current_dir(root)
                .args(args)
                .status()
                .map_err(|e| io_error(&e, "run cargo"))?;
            Ok(u8::from(!status.success()))
        }
        Step::Task(name, args) => {
            let mut args = Args::new(args.clone());
            match *name {
                "check-crate-graph" => crate_graph::command(&mut args, root, out),
                "check-traceability" => traceability::command(&mut args, root, out),
                "check-test-egress" => test_egress::command(&mut args, root, out),
                _ => docs::command(&mut args, root, out),
            }
        }
    }
}

/// Runs `steps` in order; the names of the failed steps (the first one only, unless
/// `keep_going`). `run` is the step runner (the real one spawns cargo).
///
/// # Errors
///
/// Write errors of `out` and the errors of `run`.
pub fn run_steps(
    steps: &[Step],
    keep_going: bool,
    out: &mut dyn Write,
    run: &mut dyn FnMut(&Step, &mut dyn Write) -> Result<u8>,
) -> Result<Vec<String>> {
    let mut failed = Vec::new();
    for step in steps {
        writeln!(out, "==> {}", step.display()).map_err(|e| io_error(&e, "write the report"))?;
        if run(step, out)? != 0 {
            failed.push(step.display());
            if !keep_going {
                break;
            }
        }
    }
    let summary = if failed.is_empty() {
        "check: all steps passed".to_owned()
    } else {
        format!("check: failed: {}", failed.join("; "))
    };
    writeln!(out, "{summary}").map_err(|e| io_error(&e, "write the report"))?;
    Ok(failed)
}

/// `cargo xtask check [--fix] [--no-test] [--keep-going] [-- <cargo test args>]`.
///
/// # Errors
///
/// Usage errors, a cargo that cannot be started and the errors of the in-process checks.
pub fn command(args: &mut Args, root: &Path, out: &mut dyn Write) -> Result<u8> {
    let options = Options {
        fix: args.flag("--fix"),
        no_test: args.flag("--no-test"),
        test_args: args.trailing(),
    };
    let keep_going = args.flag("--keep-going");
    args.finish()?;
    let failed = run_steps(&steps(&options), keep_going, out, &mut |step, out| {
        run_step(step, root, out)
    })?;
    Ok(u8::from(!failed.is_empty()))
}

#[cfg(test)]
mod tests;
