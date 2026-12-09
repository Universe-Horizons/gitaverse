//! Gitaverse developer tasks, run as `cargo xtask <task>` (alias in `.cargo/config.toml`).
//!
//! Port of `packages/tooling` (rust-port-plan.md §2, wave 2):
//!
//! | TypeScript | Task |
//! |---|---|
//! | `scripts/golden-record.ts` (and the recording suite of `git-cli-parsers/src/golden.test.ts`) | `golden-record`: re-records golden corpora from real git ([`golden`]) |
//! | `scripts/check-traceability.ts`, `src/traceability.ts` | `check-traceability`: features of `features.md` against the owner table of `implementation-plan.md` ([`traceability`]) |
//! | `package-graph.json` + dependency-cruiser | `check-crate-graph`: every crate's dependencies (from `cargo metadata`) against rust-port-plan.md §3 ([`crate_graph`]) |
//! | `vitest bench` | `bench`: runs the bench targets and compares them with their targets and a baseline ([`bench`]) |
//! | none (wave 6) | `syslibs`: the repository-local shim for GPUI's Linux system libraries when their `-dev` packages are missing ([`syslibs`]) |
//! | `npm run check`, `npm run rust:check` (root `package.json`) | `check`: the whole workspace gate (fmt, clippy, crate graph, traceability, docs, test egress, tests) ([`check`]) |
//! | `prettier --check` (which ignored the Markdown docs) | `check-docs`: relative links and heading anchors of every Markdown file resolve, `docs/` holds only Markdown ([`docs`]) |
//! | the `rust-coverage` CI job (retired) | `coverage`: line coverage per crate with `cargo llvm-cov` against the ADR-0003 minimums ([`coverage`]) |
//! | Stryker; the `mutation.yml` workflow (retired) | `mutants`: `cargo mutants` per crate of the mutation scope, with a minimum score each ([`mutants`]) |
//! | none (wave 6, ADR-0004 decision 9, ADR-0006 decision 5) | `check-a11y`: the desktop app's accessibility trees (start screen, demo, palette, dialogs, toast) through `gitaverse --dump-a11y` in an isolated AT-SPI session, against data-driven rules ([`a11y`]) |
//! | none (Analyse with Claude, ADR-0007) | `check-test-egress`: no test builds the OS keychain, the real HTTP client against a real host or next to the Claude client, or reads `ANTHROPIC_API_KEY`, and no test can run the user's real `claude` ([`test_egress`]) |
//! | none (wave 6, ADR-0006 decision 6) | `measure-memory`: total PSS of the release app under Xvfb on the start screen, the demo, the 100k history and the scenarios of the memory plan (whole history, huge diff, open/close cycles, many tabs, refresh soak), against the memory budget ([`memory`]) |
//! | none (packaging) | `notices`: the licence files the packages ship, `THIRD-PARTY-LICENSES.txt` regenerated with cargo-about for both programs and every release target, and the copies of Gitaverse's own licence files; `--check` for CI ([`notices`]) |
//!
//! `typecheck-dir` and the custom `ESLint` rules have no counterpart: the compiler and clippy
//! cover them.
//!
//! Exit codes: 0 success, 1 the check failed (or a recording or benchmark failed), 2 usage or
//! environment error.

use std::io::Write;
use std::path::{Path, PathBuf};

use gitaverse_kernel::{AppError, ErrorCode, Message, Result};

pub mod a11y;
pub mod bench;
pub mod check;
pub mod coverage;
pub mod crate_graph;
pub mod docs;
pub mod golden;
mod markdown;
pub mod memory;
pub mod mutants;
pub mod notices;
pub mod syslibs;
pub mod test_egress;
pub mod traceability;

/// An error of a task, with its text as the message fallback (the constructor redacts it).
pub(crate) fn xtask_error(code: ErrorCode, key: &'static str, text: String) -> AppError {
    AppError::new(code, Message::new(key, text))
}

pub(crate) fn usage_error(text: &str) -> AppError {
    xtask_error(ErrorCode::InvalidArgument, "xtask.usage", text.to_owned())
}

pub(crate) fn io_error(error: &std::io::Error, what: &str) -> AppError {
    xtask_error(ErrorCode::Io, "xtask.io", format!("cannot {what}: {error}"))
}

/// Reads a UTF-8 text file.
pub(crate) fn read_text(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).map_err(|e| {
        io_error(&e, &format!("read {}", path.display())).with_path(path.display().to_string())
    })
}

/// The cargo executable: `CARGO` when run through cargo, else `cargo` from `PATH`.
pub(crate) fn cargo_program() -> std::ffi::OsString {
    std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into())
}

/// The repository root (two levels above this crate's manifest).
pub fn repo_root() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .and_then(Path::parent)
        .map_or_else(|| manifest.to_path_buf(), Path::to_path_buf)
}

/// Command-line arguments of a task, consumed option by option.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Args {
    rest: Vec<String>,
    trailing: Vec<String>,
}

impl Args {
    /// The arguments after the task name; everything after `--` is kept apart.
    pub fn new(args: Vec<String>) -> Self {
        let mut rest = args;
        let trailing = match rest.iter().position(|a| a == "--") {
            Some(i) => {
                let tail = rest.split_off(i);
                tail.into_iter().skip(1).collect()
            }
            None => Vec::new(),
        };
        Self { rest, trailing }
    }

    /// Removes every `name`; true if there was one.
    pub fn flag(&mut self, name: &str) -> bool {
        let before = self.rest.len();
        self.rest.retain(|a| a != name);
        self.rest.len() != before
    }

    /// Removes every `name <value>` / `name=<value>` and returns the values.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` when `name` is last, with no value.
    pub fn options(&mut self, name: &str) -> Result<Vec<String>> {
        self.take(name, true)
    }

    fn take(&mut self, name: &str, value_required: bool) -> Result<Vec<String>> {
        let prefix = format!("{name}=");
        let mut values = Vec::new();
        let mut kept = Vec::new();
        let mut items = std::mem::take(&mut self.rest).into_iter();
        while let Some(arg) = items.next() {
            if arg == name {
                match items.next() {
                    Some(value) => values.push(value),
                    None if value_required => {
                        return Err(usage_error(&format!("{name} needs a value")));
                    }
                    None => {}
                }
            } else if let Some(value) = arg.strip_prefix(&prefix) {
                values.push(value.to_owned());
            } else {
                kept.push(arg);
            }
        }
        self.rest = kept;
        Ok(values)
    }

    /// The value of `name` (the last one when repeated).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` when `name` is last, with no value.
    pub fn option(&mut self, name: &str) -> Result<Option<String>> {
        Ok(self.take(name, true)?.pop())
    }

    /// The value of `name`; a trailing `name` without a value counts as absent.
    ///
    /// # Errors
    ///
    /// Never; the `Result` keeps the option helpers uniform.
    pub fn option_or_bare(&mut self, name: &str) -> Result<Option<String>> {
        Ok(self.take(name, false)?.pop())
    }

    /// The remaining arguments, which must not be options.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an unknown option.
    pub fn positionals(&mut self) -> Result<Vec<String>> {
        if let Some(option) = self.rest.iter().find(|a| a.starts_with('-')) {
            return Err(usage_error(&format!("unknown option `{option}`")));
        }
        Ok(std::mem::take(&mut self.rest))
    }

    /// The arguments after `--`.
    pub fn trailing(&mut self) -> Vec<String> {
        std::mem::take(&mut self.trailing)
    }

    /// Checks that every argument was consumed.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` naming the first unexpected argument.
    pub fn finish(&mut self) -> Result<()> {
        let unexpected = self.rest.first().or(self.trailing.first());
        match unexpected {
            Some(arg) if arg.starts_with('-') => {
                Err(usage_error(&format!("unknown option `{arg}`")))
            }
            Some(arg) => Err(usage_error(&format!("unexpected argument `{arg}`"))),
            None => Ok(()),
        }
    }
}

/// A task: its names (the first is listed), a summary and its usage.
struct Task {
    names: &'static [&'static str],
    summary: &'static str,
    usage: &'static str,
    run: fn(&mut Args, &Path, &mut dyn Write) -> Result<u8>,
}

const TASKS: [Task; 13] = [
    Task {
        names: &["check"],
        summary: "run the whole gate: fmt, clippy, crate graph, traceability, docs, test egress, tests",
        usage: "[--fix] [--no-test] [--keep-going] [-- <cargo test args>]",
        run: check::command,
    },
    Task {
        names: &["golden-record"],
        summary: "re-record golden corpora from real git",
        usage: "[--git <binary>] [--out <dir>] [--only parsers|tests] [<case filter>...] \
                [-- <cargo test args>]",
        run: golden::command,
    },
    Task {
        names: &["check-traceability"],
        summary: "check that every feature up to a version has an owner row",
        usage: "[--strict] [--max-version 0.6]",
        run: traceability::command,
    },
    Task {
        names: &["check-crate-graph", "crate-graph"],
        summary: "check crate dependencies against rust-port-plan.md section 3",
        usage: "[--strict]",
        run: crate_graph::command,
    },
    Task {
        names: &["check-test-egress"],
        summary: "check that no test reaches the Anthropic API, the OS keychain or a real host",
        usage: "",
        run: test_egress::command,
    },
    Task {
        names: &["check-docs"],
        summary: "check the relative links and anchors of every Markdown file; docs/ is Markdown only",
        usage: "",
        run: docs::command,
    },
    Task {
        names: &["bench"],
        summary: "run the benchmarks and compare them with their targets",
        usage: "[-p <crate>]... [--filter <text>] [--save <file>] [--baseline <file>] \
                [--tolerance <percent>]",
        run: bench::command,
    },
    Task {
        names: &["coverage"],
        summary: "measure line coverage per crate and check it against its minimum",
        usage: "[--report-only] [--list]",
        run: coverage::command,
    },
    Task {
        names: &["mutants"],
        summary: "run cargo mutants per crate of the scope and check the scores",
        usage: "[-p <crate>]... [--jobs <n>] [--memory-max <GiB>] [--list]",
        run: mutants::command,
    },
    Task {
        names: &["measure-memory"],
        summary: "measure the release app's total PSS under Xvfb against the memory budget",
        usage: "[--binary <file>] [--scenario empty|demo|100k|history-100k|history-1m|diff|cycle|\
                tabs-<n>|soak|all|<folder>]... [--runs 3] [--settle-secs 8] [--env KEY=VALUE]... \
                [--breakdown] [--report] [--budget-mb 250]",
        run: memory::command,
    },
    Task {
        names: &["check-a11y"],
        summary: "check the desktop app's accessibility tree (Linux, isolated AT-SPI session)",
        usage: "[--release] [--dump <file>]",
        run: a11y::command,
    },
    Task {
        names: &["notices"],
        summary: "regenerate the licence files the packages ship (cargo-about 0.9.3)",
        usage: "[--check]",
        run: notices::command,
    },
    Task {
        names: &["syslibs"],
        summary: "create the Linux system-library shim GPUI needs without -dev packages",
        usage: "[--quiet]",
        run: syslibs::command,
    },
];

fn usage(out: &mut dyn Write) -> std::io::Result<()> {
    writeln!(out, "usage: cargo xtask <task> [args...]")?;
    writeln!(out)?;
    writeln!(out, "tasks:")?;
    for task in &TASKS {
        writeln!(out, "  {:<20} {}", task.names[0], task.summary)?;
        writeln!(out, "  {:<20} {}", "", task.usage)?;
    }
    Ok(())
}

/// Runs the task named by `argv[0]` with the remaining arguments against the repository at
/// `root`, writing reports to `out` and problems to `err`. Returns the process exit code.
pub fn run(argv: Vec<String>, root: &Path, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let mut argv = argv.into_iter();
    // Errors writing to the terminal cannot be reported anywhere else.
    let Some(name) = argv
        .next()
        .filter(|n| !matches!(n.as_str(), "-h" | "--help" | "help"))
    else {
        let _ = usage(out);
        return 0;
    };
    let Some(task) = TASKS.iter().find(|t| t.names.contains(&name.as_str())) else {
        let _ = writeln!(err, "xtask: unknown task `{name}`");
        let _ = usage(err);
        return 2;
    };
    let mut args = Args::new(argv.collect());
    match (task.run)(&mut args, root, out) {
        Ok(code) => code,
        Err(e) => {
            let _ = writeln!(err, "xtask {name}: {e}");
            if let Some(stderr) = e.details().stderr_tail() {
                let _ = writeln!(err, "{stderr}");
            }
            if e.code() == ErrorCode::InvalidArgument {
                let _ = writeln!(err, "usage: cargo xtask {name} {}", task.usage);
            }
            2
        }
    }
}

#[cfg(test)]
mod tests;
