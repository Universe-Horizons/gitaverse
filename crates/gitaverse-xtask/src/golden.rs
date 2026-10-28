//! `golden-record`: re-records golden corpora with a specific git binary (port of
//! `packages/tooling/scripts/golden-record.ts`, and of the `GOLDEN_RECORD=1` recording suite of
//! `packages/git-cli-parsers/src/golden.test.ts`, whose Rust test waived it to this task).
//!
//! Two parts:
//!
//! - **The git-parsers corpus** (`crates/gitaverse-git-parsers/tests/golden/<dir>/git-<version>/`)
//!   is recorded here: every case of the corpus (`gitaverse_git_fixtures::parsers_corpus`,
//!   feature `parsers-corpus`, which the git-parsers golden tests verify) builds its fixture
//!   repository, runs its git commands, normalises temporary paths to `/FIXTURE`, parses the
//!   output and writes `<name>.input` (plus `<name>.<key>.input`) and `<name>.expected.json`.
//! - **Golden tests that record themselves** through `gitaverse_testing::golden`
//!   (`record_golden`/`verify_golden` with `GoldenOptions::from_env`) are driven like the
//!   TypeScript script drives Vitest: `cargo test --workspace --test '*golden*'` with
//!   `GOLDEN_RECORD=1` and `GITAVERSE_TEST_GIT`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use gitaverse_kernel::{ErrorCode, Result};
use gitaverse_test_support::git_env::{IsolatedGitEnv, IsolatedGitEnvOptions};

use crate::{Args, cargo_program, io_error, usage_error, xtask_error};

pub mod ordered;

use gitaverse_git_fixtures::parsers_corpus::{
    Inputs, build_case_repo, caps_for, folder_for, git_version_output, golden_cases,
    golden_folders, normalize_paths, read_inputs,
};
use ordered::{OrderedJson, expected_json_text};

/// The crate that owns the parser corpus.
const PARSERS_CRATE: &str = "gitaverse-git-parsers";

/// Which parts [`command`] runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The git-parsers corpus.
    Parsers,
    /// The self-recording golden tests (`cargo test`).
    Tests,
}

/// Options of [`record_parsers_corpus`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsersOptions {
    /// The git executable (default: `GITAVERSE_TEST_GIT`, then `git` from `PATH`).
    pub git: Option<PathBuf>,
    /// The corpus root: files go to `<root>/<dir>/git-<version>/`. The checked-in corpus is
    /// `gitaverse_git_fixtures::parsers_corpus::corpus_root()`
    /// (`crates/gitaverse-git-parsers/tests/golden`).
    pub corpus_root: PathBuf,
    /// Record only cases whose `<dir>/<name>` contains one of these (all when empty).
    pub filters: Vec<String>,
}

/// What [`record_parsers_corpus`] did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsersSummary {
    /// The version folder (`git-2.43.0`).
    pub folder: String,
    /// Cases written.
    pub recorded: Vec<String>,
    /// Cases whose output did not parse, with the error.
    pub failed: Vec<(String, String)>,
}

fn input_file(name: &str, key: &str) -> String {
    if key == "stdout" {
        format!("{name}.input")
    } else {
        format!("{name}.{key}.input")
    }
}

/// The checked-in file whose key order a new `.expected.json` follows: the file being
/// replaced, else the same case in the checked-in corpus (same version folder first, then the
/// newest folder that has the case).
fn key_order_template(dest: &Path, dir: &str, folder: &str, name: &str) -> Option<OrderedJson> {
    let read = |path: &Path| {
        fs::read_to_string(path)
            .ok()
            .and_then(|t| OrderedJson::parse(&t))
    };
    if let Some(t) = read(dest) {
        return Some(t);
    }
    let mut folders = golden_folders(dir);
    folders.retain(|f| f != folder && read_inputs(dir, f, name).is_some());
    std::iter::once(folder.to_owned())
        .chain(folders.into_iter().rev())
        .find_map(|f| {
            read(
                &gitaverse_git_fixtures::parsers_corpus::corpus_dir(dir)
                    .join(f)
                    .join(format!("{name}.expected.json")),
            )
        })
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            io_error(&e, "create the golden folder").with_path(parent.display().to_string())
        })?;
    }
    fs::write(path, bytes)
        .map_err(|e| io_error(&e, "write a golden file").with_path(path.display().to_string()))
}

/// Re-records the git-parsers corpus with the git of `opts` (port of the recording suite of
/// `golden.test.ts` and of `__fixtures__/golden-record.ts`).
///
/// # Errors
///
/// `GitNotFound` when git cannot report a version, `Io` when a file cannot be written. A case
/// whose output does not parse is reported in the summary and not written.
pub fn record_parsers_corpus(opts: &ParsersOptions) -> Result<ParsersSummary> {
    let env = IsolatedGitEnv::with_options(IsolatedGitEnvOptions {
        git: opts.git.as_ref().map(|g| g.as_os_str().to_owned()),
        ..IsolatedGitEnvOptions::default()
    });
    let root = env.root().to_path_buf();
    let probe = git_version_output(&env);
    let version = gitaverse_git_parsers::parse_git_version(&String::from_utf8_lossy(&probe))
        .map_err(|e| {
            xtask_error(
                ErrorCode::GitNotFound,
                "xtask.golden.gitVersion",
                format!(
                    "cannot read the version of {}: {e}",
                    env.git_program().to_string_lossy()
                ),
            )
        })?;
    let caps = caps_for(&version);
    let folder = folder_for(&version);
    let mut summary = ParsersSummary {
        folder: folder.clone(),
        ..ParsersSummary::default()
    };
    for case in golden_cases() {
        let label = format!("{}/{}", case.dir, case.name);
        if !opts.filters.is_empty() && !opts.filters.iter().any(|f| label.contains(f.as_str())) {
            continue;
        }
        let repo = build_case_repo(&env, &case);
        let inputs: Inputs = (case.record)(&repo, &caps, &root)
            .into_iter()
            .map(|(k, v)| (k, normalize_paths(&v, &root)))
            .collect();
        let parsed = match (case.parse)(&inputs, &caps, None) {
            Ok(v) => v,
            Err(e) => {
                summary.failed.push((label, e.to_string()));
                continue;
            }
        };
        let base = opts.corpus_root.join(case.dir).join(&folder);
        for (key, bytes) in &inputs {
            write_file(&base.join(input_file(&case.name, key)), bytes)?;
        }
        let dest = base.join(format!("{}.expected.json", case.name));
        let template = key_order_template(&dest, case.dir, &folder, &case.name);
        let text = expected_json_text(&parsed, template.as_ref()).map_err(|e| {
            xtask_error(
                ErrorCode::Internal,
                "xtask.golden.serialise",
                format!("{label}: {e}"),
            )
        })?;
        write_file(&dest, text.as_bytes())?;
        summary.recorded.push(label);
    }
    Ok(summary)
}

/// The `cargo test` invocation of the self-recording golden tests.
pub fn tests_command(root: &Path, git: Option<&Path>, extra: &[String]) -> Command {
    let mut cmd = Command::new(cargo_program());
    cmd.current_dir(root)
        .args([
            "test",
            "--workspace",
            "--exclude",
            "gitaverse-xtask",
            "--test",
            "*golden*",
        ])
        .args(extra)
        .env("GOLDEN_RECORD", "1");
    if let Some(git) = git {
        cmd.env("GITAVERSE_TEST_GIT", git);
    }
    cmd
}

/// `golden-record [--git <binary>] [--out <dir>] [--only parsers|tests] [<case filter>...]
/// [-- <cargo test arguments>]`.
///
/// # Errors
///
/// `InvalidArgument` for bad options, `Io` when cargo cannot run or a file cannot be written,
/// `GitNotFound` when git does not run.
pub fn command(args: &mut Args, root: &Path, out: &mut dyn Write) -> Result<u8> {
    let git = args.option("--git")?.map(PathBuf::from);
    let out_dir = args.option("--out")?.map(PathBuf::from);
    let only = match args.option("--only")?.as_deref() {
        None => None,
        Some("parsers") => Some(Part::Parsers),
        Some("tests") => Some(Part::Tests),
        Some(other) => {
            return Err(usage_error(&format!(
                "--only takes `parsers` or `tests`, not `{other}`"
            )));
        }
    };
    let filters = args.positionals()?;
    let extra = args.trailing();
    let report = |out: &mut dyn Write, line: String| {
        writeln!(out, "{line}").map_err(|e| io_error(&e, "write the report"))
    };
    let mut failed = false;
    if only != Some(Part::Tests) {
        let corpus_root = out_dir.clone().unwrap_or_else(|| {
            root.join("crates")
                .join(PARSERS_CRATE)
                .join("tests")
                .join("golden")
        });
        let summary = record_parsers_corpus(&ParsersOptions {
            git: git.clone(),
            corpus_root: corpus_root.clone(),
            filters,
        })?;
        report(
            out,
            format!(
                "golden-record: {} {PARSERS_CRATE} cases recorded for {} under {}",
                summary.recorded.len(),
                summary.folder,
                corpus_root.display()
            ),
        )?;
        for (label, error) in &summary.failed {
            report(out, format!("  failed: {label}: {error}"))?;
        }
        failed |= !summary.failed.is_empty();
    }
    if only != Some(Part::Parsers) {
        if out_dir.is_some() {
            report(
                out,
                "golden-record: self-recording golden tests write in place; skipped with --out"
                    .to_owned(),
            )?;
        } else {
            report(
                out,
                "golden-record: running the golden tests with GOLDEN_RECORD=1".to_owned(),
            )?;
            let status = tests_command(root, git.as_deref(), &extra)
                .status()
                .map_err(|e| io_error(&e, "run `cargo test`"))?;
            failed |= !status.success();
        }
    }
    Ok(u8::from(failed))
}

#[cfg(test)]
mod tests;
